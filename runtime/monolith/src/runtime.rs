use std::sync::Arc;

use hive_domain::port::service::directory_enrollment::IamEnrollmentFence;
use telegraph_setup::runtime::{
    combine_results, shutdown_owned_runtime, shutdown_owned_tasks, start_owned_http_with_profile,
    wait_for_background_failure, OwnedTaskAbortGuard,
};
#[cfg(test)]
use tokio::task::JoinHandle;

use crate::config::{load_monolith_config, MonolithConfig};
use crate::in_process_account_lifecycle::{
    InProcessHiveToManifestoArchive, InProcessIamToHiveLifecycle, InProcessIamToManifestoLifecycle,
};
use crate::in_process_binding_grant::InProcessBindingGrantClient;
use crate::in_process_directory_enrollment::{InProcessDirectory, InProcessEnrollmentFence};
use crate::in_process_iam_signer::InProcessIamOrganizationSignerClient;
use crate::in_process_reset_delivery::InProcessResetDeliveryGate;
use crate::in_process_work_administration::InProcessWorkAdministration;
use crate::routes::{compose_routes, MonolithRouters};

/// Compose nested service runtimes and serve the monolith HTTP stack.
///
/// # Errors
///
/// Returns an error if configuration loading, nested application setup, or
/// server bind fails, or if the in-process `IAM` signer or `Manifesto` grant
/// reader is unavailable.
struct MonolithApps {
    iam: iam_setup::app::IAMRustyApp,
    telegraph: telegraph_setup::TelegraphApp,
    hive: hive_setup::Application,
    manifesto: manifesto_setup::Application,
    lazaret: lazaret_setup::Application,
    work_connect: Option<work_connect_setup::Application>,
}

async fn boot_monolith_apps(
    cfg: MonolithConfig,
) -> anyhow::Result<(rustycog::config::ServerConfig, MonolithApps)> {
    let MonolithConfig {
        server,
        iam,
        telegraph,
        hive,
        manifesto,
        lazaret,
    } = cfg;
    let work_connect = setup_work_connect(&server).await?;
    let iam_to_hive = InProcessIamToHiveLifecycle::new();
    let iam_to_manifesto = InProcessIamToManifestoLifecycle::new();
    let hive_to_manifesto = InProcessHiveToManifestoArchive::new();

    let iam_app = Box::pin(iam_setup::app::build_app_state_with_outbound(
        iam,
        None,
        iam_setup::app::IamOutboundOverrides {
            hive_lifecycle: Some(Arc::new(iam_to_hive.clone())),
            manifesto_lifecycle: Some(Arc::new(iam_to_manifesto.clone())),
        },
    ))
    .await?;
    let hive_outbound = hive_outbound(
        &iam_app,
        work_connect.as_ref(),
        &hive.directory_enrollment,
        Arc::new(hive_to_manifesto.clone()),
    )?;
    let telegraph_app = setup_telegraph(telegraph, &iam_app).await?;
    let hive_app = Box::pin(
        hive_setup::AppBuilder::new(hive)
            .with_outbound(hive_outbound)
            .build(),
    )
    .await?;
    iam_to_hive.bind(&hive_app.account_lifecycle())?;
    let manifesto_app = Box::pin(setup_manifesto(manifesto, &hive_app)).await?;
    iam_to_manifesto.bind(&manifesto_app.project_lifecycle())?;
    hive_to_manifesto.bind(&manifesto_app.project_lifecycle())?;
    anyhow::ensure!(
        iam_to_hive.is_bound() && iam_to_manifesto.is_bound() && hive_to_manifesto.is_bound(),
        "All monolith account-lifecycle bridges must be bound before starting background tasks"
    );
    let grants = grant_overrides(&manifesto_app)?;
    let lazaret_app = Box::pin(
        lazaret_setup::AppBuilder::new(lazaret)
            .with_outbound(grants)
            .build(),
    )
    .await?;
    Ok((
        server,
        MonolithApps {
            iam: iam_app,
            telegraph: telegraph_app,
            hive: hive_app,
            manifesto: manifesto_app,
            lazaret: lazaret_app,
            work_connect,
        },
    ))
}

/// Boot and serve the monolith runtime with all enabled hexagonal services.
///
/// # Errors
/// Returns an error if configuration loading, service initialization, or HTTP serving fails.
pub async fn run() -> anyhow::Result<()> {
    setup_logging_once();
    let (server, apps) = Box::pin(boot_monolith_apps(load_monolith_config()?)).await?;

    let mut iam_tasks = apps.iam.start_background_tasks();
    let mut background_tasks = Vec::new();
    background_tasks.extend(apps.telegraph.start_background_tasks());
    background_tasks.extend(apps.hive.start_background_tasks());
    background_tasks.extend(apps.manifesto.start_background_tasks());
    background_tasks.extend(apps.lazaret.start_background_tasks());

    let mut children = vec![
        ("iam", apps.iam.readiness()),
        ("telegraph", apps.telegraph.readiness()),
        ("hive", apps.hive.readiness()),
        ("manifesto", apps.manifesto.readiness()),
        ("lazaret", apps.lazaret.readiness()),
    ];
    if let Some(app) = &apps.work_connect {
        children.push(("work-connect", app.readiness()));
    }
    let readiness = std::sync::Arc::new(readiness::ReadinessProbe::aggregate("monolith", children));

    let manifesto_router = apps.manifesto.router_for_server(&server)?;
    let router = compose_routes(
        MonolithRouters {
            iam: apps.iam.router(),
            telegraph: apps.telegraph.router(),
            hive: apps.hive.router(),
            manifesto: manifesto_router,
            lazaret: apps.lazaret.router(),
            work_connect: apps
                .work_connect
                .as_ref()
                .map(work_connect_setup::Application::router),
        },
        readiness,
    );

    let _abort_iam = OwnedTaskAbortGuard::new(&iam_tasks);
    let _abort_background = OwnedTaskAbortGuard::new(&background_tasks);
    let (result, mut http) = serve_monolith_http(
        router,
        server,
        &mut iam_tasks,
        &mut background_tasks,
        apps.work_connect.as_ref(),
    )
    .await;
    background_tasks.append(&mut iam_tasks);
    let stop = async {
        let (iam, telegraph, (), (), ()) = tokio::join!(
            apps.iam.stop_background_tasks(),
            apps.telegraph.stop_background_tasks(),
            apps.hive.stop_background_tasks(),
            apps.manifesto.stop_background_tasks(),
            apps.lazaret.stop_background_tasks(),
        );
        combine_results(iam, telegraph)
    };
    let cleanup = if let Some(http) = &mut http {
        shutdown_owned_runtime(&mut background_tasks, http, stop)
            .await
            .map(|_| ())
    } else {
        shutdown_owned_tasks(&mut background_tasks, stop).await
    };
    combine_results(result, cleanup)
}

async fn serve_monolith_http(
    router: axum::Router,
    server: rustycog::config::ServerConfig,
    iam_tasks: &mut Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
    background_tasks: &mut Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
    work_connect: Option<&work_connect_setup::Application>,
) -> (anyhow::Result<()>, Option<rustycog::http::OwnedHttpServer>) {
    let tls_profile = if server.tls_require_client_cert {
        security_invariants::TlsPolicyProfile::MutualTls
    } else {
        security_invariants::TlsPolicyProfile::TlsOptionalClientCert
    };
    match start_owned_http_with_profile(router, server, tls_profile).await {
        Ok(mut http) => {
            let result = tokio::select! {
                signal = tokio::signal::ctrl_c() => signal.map_err(Into::into),
                result = http.wait_for_server_exit() => result.and_then(|()| Err(anyhow::anyhow!("Monolith HTTP exited unexpectedly"))),
                result = iam_setup::app::wait_for_background_failure(iam_tasks) => result,
                result = wait_for_background_failure(background_tasks) => result,
                result = maintain_work_proofs(work_connect) => result,
            };
            (result, Some(http))
        }
        Err(error) => (Err(error), None),
    }
}

async fn setup_manifesto(
    config: manifesto_configuration::AppConfig,
    hive: &hive_setup::Application,
) -> anyhow::Result<manifesto_setup::Application> {
    let outbound = manifesto_setup::ManifestoOutboundOverrides {
        directory: Some(Arc::new(
            crate::in_process_directory_enrollment::ProjectDirectory(hive.project_access()),
        )),
        custody: Some(Arc::new(
            crate::in_process_directory_enrollment::ProjectProtection(
                hive.state.command_service.clone(),
            ),
        )),
    };
    Box::pin(manifesto_setup::Application::with_outbound(
        config,
        None,
        manifesto_setup::runtime_maintenance::RuntimeMaintenanceOverrides::default(),
        outbound,
    ))
    .await
}

fn hive_outbound(
    iam: &iam_setup::app::IAMRustyApp,
    work: Option<&work_connect_setup::Application>,
    enrollment: &hive_configuration::directory_enrollment::DirectoryEnrollmentConfig,
    manifesto_archive: Arc<dyn hive_setup::ManifestoOrgArchiveClient>,
) -> anyhow::Result<hive_setup::HiveOutboundOverrides> {
    let iam_enrollment_fence: Option<Arc<dyn IamEnrollmentFence>> = if enrollment.enabled {
        let fence = iam.directory_enrollment_fence().ok_or_else(|| {
            anyhow::anyhow!("Enabled Hive enrollment requires the in-process IAM fence")
        })?;
        Some(Arc::new(InProcessEnrollmentFence(fence)))
    } else {
        None
    };
    Ok(hive_setup::HiveOutboundOverrides {
        verified_address: Some(Arc::new(
            crate::in_process_verified_address::InProcessVerifiedAddress(
                iam.verified_address()
                    .ok_or_else(|| anyhow::anyhow!("IAM verified-address authority unavailable"))?,
            ),
        )),
        directory: if enrollment.provisioning {
            let app =
                work.ok_or_else(|| anyhow::anyhow!("Directory provisioning requires WorkConnect"))?;
            Some(Arc::new(InProcessDirectory(app.directory_control())))
        } else {
            None
        },
        iam_organization_signer: Some(in_process_iam_signer(iam)?),
        iam_work_connections: Some(Arc::new(InProcessWorkAdministration(
            iam.work_administration(),
        ))),
        iam_enrollment_fence,
        manifesto_archive: Some(manifesto_archive),
    })
}

fn grant_overrides(
    app: &manifesto_setup::Application,
) -> anyhow::Result<lazaret_setup::LazaretOutboundOverrides> {
    let reader = app.binding_grant_snapshots().ok_or_else(|| {
        anyhow::anyhow!(
            "Manifesto binding grant snapshot reader unavailable; refusing HTTP fallback in monolith (ADR-0104 fail-closed)"
        )
    })?;
    Ok(lazaret_setup::LazaretOutboundOverrides {
        binding_grant_snapshots: Some(Arc::new(InProcessBindingGrantClient::new(reader))),
    })
}

async fn maintain_work_proofs(app: Option<&work_connect_setup::Application>) -> anyhow::Result<()> {
    let Some(app) = app else {
        return std::future::pending().await;
    };
    app.maintain_proofs().await;
    Err(anyhow::anyhow!("WorkConnect proof cleanup exited"))
}

async fn setup_work_connect(
    server: &rustycog::config::ServerConfig,
) -> anyhow::Result<Option<work_connect_setup::Application>> {
    if std::env::var_os("WORK_CONNECT_CONFIG").is_none() {
        return Ok(None);
    }
    anyhow::ensure!(
        server.tls_enabled && (server.port == 0 || server.port == server.tls_port),
        "WorkConnect requires a TLS-only monolith listener"
    );
    let config = work_connect_configuration::Config::load()?;
    Ok(Some(
        Box::pin(work_connect_setup::AppBuilder::new(config).build()).await?,
    ))
}

async fn setup_telegraph(
    config: telegraph_configuration::TelegraphConfig,
    iam: &iam_setup::app::IAMRustyApp,
) -> anyhow::Result<telegraph_setup::TelegraphApp> {
    let outbound = telegraph_setup::TelegraphOutboundOverrides {
        reset_delivery_gate: Some(Arc::new(InProcessResetDeliveryGate(
            iam.reset_delivery_authority(),
        ))),
    };
    Box::pin(
        telegraph_setup::AppBuilder::new(config)
            .with_outbound(outbound)
            .build(),
    )
    .await
}

fn in_process_iam_signer(
    iam_app: &iam_setup::app::IAMRustyApp,
) -> anyhow::Result<Arc<dyn hive_domain::port::service::IamOrganizationSignerClient>> {
    let iam_signer_facade = iam_app.organization_signer().ok_or_else(|| {
        anyhow::anyhow!(
            "IAM organization signer façade unavailable; refusing HTTP fallback in monolith (ADR-0306 fail-closed)"
        )
    })?;
    Ok(Arc::new(InProcessIamOrganizationSignerClient::new(
        iam_signer_facade,
    )))
}

fn setup_logging_once() {
    let env_filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .try_init();
}

#[cfg(test)]
async fn wait_for_shutdown_or_failure(
    server: &mut JoinHandle<anyhow::Result<()>>,
    iam_tasks: &mut Vec<JoinHandle<anyhow::Result<()>>>,
    background_tasks: &mut Vec<JoinHandle<anyhow::Result<()>>>,
) -> (anyhow::Result<()>, bool) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Shutdown signal received; stopping monolith runtime");
            (Ok(()), false)
        }
        result = server => (telegraph_setup::runtime::flatten_join_result("Monolith HTTP server", result), true),
        result = iam_setup::app::wait_for_background_failure(iam_tasks) => (result, false),
        result = wait_for_background_failure(background_tasks) => (result, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct Owner(Arc<AtomicUsize>);
    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn monolith_observes_finished_telegraph_error_and_panic_then_drains_without_other_services(
    ) {
        for panic in [false, true] {
            let destroyed = Arc::new(AtomicUsize::new(0));
            let owner = Owner(destroyed.clone());
            let mut server = tokio::spawn(async move {
                let _owner = owner;
                std::future::pending::<()>().await;
                Ok(())
            });
            let mut background = vec![tokio::spawn(async move {
                assert!(!panic, "Telegraph panic witness");
                anyhow::bail!("Telegraph error witness")
            })];
            while !background[0].is_finished() {
                tokio::task::yield_now().await;
            }
            // IAM's existing contract rejects an empty worker set; a pending
            // owned handle models the host without constructing IAM itself.
            let mut iam = vec![tokio::spawn(std::future::pending())];
            let _abort_iam = OwnedTaskAbortGuard::new(&iam);
            let _abort_background = OwnedTaskAbortGuard::new(&background);
            let _abort_http = OwnedTaskAbortGuard::new(std::slice::from_ref(&server));
            let (result, server_finished) =
                wait_for_shutdown_or_failure(&mut server, &mut iam, &mut background).await;
            let error = result.unwrap_err().to_string();
            assert!(error.contains(if panic {
                "Telegraph panic witness"
            } else {
                "Telegraph error witness"
            }));
            assert!(!server_finished);
            assert!(background.is_empty());
            background.append(&mut iam);
            background.push(server);
            let started = tokio::time::Instant::now();
            shutdown_owned_tasks(&mut background, async { Ok(()) })
                .await
                .unwrap();
            assert!(started.elapsed() < Duration::from_secs(6));
            assert_eq!(destroyed.load(Ordering::SeqCst), 1);
            assert!(background.is_empty());
        }
    }

    #[tokio::test]
    async fn monolith_disabled_telegraph_keeps_http_alive() {
        let mut server = tokio::spawn(std::future::pending());
        let mut iam = vec![tokio::spawn(std::future::pending())];
        let _abort_iam = OwnedTaskAbortGuard::new(&iam);
        let _abort_http = OwnedTaskAbortGuard::new(std::slice::from_ref(&server));
        let mut background = Vec::new();
        assert!(tokio::time::timeout(
            Duration::from_millis(30),
            wait_for_shutdown_or_failure(&mut server, &mut iam, &mut background)
        )
        .await
        .is_err());
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
        for task in iam {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    /// G-5: host composition and its adopted cleanup operate a real listener.
    #[tokio::test]
    async fn monolith_composed_http_owner_force_destroys_nested_request() {
        use tokio::io::AsyncWriteExt;
        let destroyed = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let telegraph = axum::Router::new().route(
            "/owned",
            axum::routing::get({
                let (destroyed, entered) = (destroyed.clone(), entered.clone());
                move || {
                    let owner = Owner(destroyed.clone());
                    let entered = entered.clone();
                    async move {
                        let _owner = owner;
                        entered.notify_one();
                        std::future::pending::<()>().await;
                        "unreachable"
                    }
                }
            }),
        );
        let router = compose_routes(
            MonolithRouters {
                telegraph,
                iam: axum::Router::new(),
                hive: axum::Router::new(),
                manifesto: axum::Router::new(),
                lazaret: axum::Router::new(),
                work_connect: None,
            },
            Arc::new(readiness::ReadinessProbe::new("monolith-owned-test")),
        );
        let mut http = rustycog::http::start_router_owned(
            router,
            rustycog::config::ServerConfig {
                host: "127.0.0.1".into(),
                port: 0,
                tls_enabled: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut socket = tokio::net::TcpStream::connect(http.local_addrs()[0])
            .await
            .unwrap();
        socket
            .write_all(b"GET /telegraph/owned HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), entered.notified())
            .await
            .unwrap();
        let started = tokio::time::Instant::now();
        let mut background = Vec::new();
        let report = shutdown_owned_runtime(&mut background, &mut http, async { Ok(()) }).await;
        let elapsed = started.elapsed();
        let at_return = destroyed.load(Ordering::SeqCst);
        drop(socket);
        assert!(report.unwrap().forced);
        assert_eq!(
            at_return, 1,
            "nested admitted handler cannot outlive host cleanup"
        );
        assert!(elapsed < Duration::from_secs(6));
    }

    #[tokio::test]
    async fn serve_monolith_http_rejects_dual_bind_and_propagates_background_failure() {
        let mut iam = Vec::new();
        let mut bg = Vec::new();
        let bad_tls = rustycog::config::ServerConfig {
            host: "127.0.0.1".into(),
            port: 8080,
            tls_enabled: true,
            tls_port: 8443,
            tls_require_client_cert: true,
            tls_client_ca_path: "/certs/ca.crt".into(),
            ..Default::default()
        };
        let (err, server) =
            super::serve_monolith_http(axum::Router::new(), bad_tls, &mut iam, &mut bg, None).await;
        assert!(err.is_err());
        assert!(server.is_none());

        let mut failing_bg = vec![tokio::spawn(async { Err(anyhow::anyhow!("boom")) })];
        let local_cfg = rustycog::config::ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: false,
            ..Default::default()
        };
        let (res, http) = super::serve_monolith_http(
            axum::Router::new(),
            local_cfg,
            &mut iam,
            &mut failing_bg,
            None,
        )
        .await;
        assert!(res.is_err());
        if let Some(mut running) = http {
            let _ = shutdown_owned_runtime(&mut bg, &mut running, async { Ok(()) }).await;
        }
    }
}
