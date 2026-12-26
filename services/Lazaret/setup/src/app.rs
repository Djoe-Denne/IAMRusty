//! Composition root: typed config, pool, empty registry, deny-all checker, workload identity.

use std::path::Path;
use std::sync::Arc;

use anyhow::Error;
use apparatus_contracts::runtime::RuntimeControlPort;
use axum::Router;
use lazaret_application::{
    empty_command_registry, EmptyPluginLocator, GrantService, IdentityService, InvokeService,
    NamespacedDigestDnsPluginLocator, PluginEndpointLocator, StaticPluginLocator,
};
use lazaret_application::{
    runtime::{RuntimeIdentityAuthority, RuntimeSessionService},
    runtime_cutover::{LegacyDirectoryGuard, RuntimeCutoverGuard},
};
use lazaret_configuration::AppConfig;
use lazaret_domain::runtime::{RuntimeAdmissionGuard, RuntimeStore};
use lazaret_domain::{
    AsyncKvStore, BindingGrantSnapshotPort, ConnectorRegistry, EnrollmentNonceRegistrar,
    EnrollmentStore, IdentityError, SecretResolver, WorkloadAttestor,
};
use lazaret_http::{
    create_router, with_operator_nonces, with_runtime_session, DEFAULT_OPERATOR_PEER_SAN,
    SERVICE_PREFIX,
};
#[cfg(test)]
use lazaret_infra::attestation::OperatorNonceStore;
use lazaret_infra::{
    attestation::{
        ClusterWorkloadAttestor, HttpTokenReviewClient, NonceStore, PostgresOperatorNonceStore,
    },
    build_identity_service, DeniedSecretResolver, HttpBindingGrantClient, KvPurgeEventConsumer,
    NamedConnectorProxy, PlatformInternalCa, PostgresKvStore, RedisKvStore,
    VaultHttpSecretResolver,
};
use lazaret_infra::{
    runtime_control::{DisabledRuntimeControl, HttpRuntimeControl},
    runtime_store::PostgresRuntimeStore,
};
use readiness::{attach_ready, ComponentStatus, ReadinessProbe};
use rustycog::command::GenericCommandService;
use rustycog::config::{QueueConfig, ServerConfig};
use rustycog::db::DbConnectionPool;
use rustycog::http::{AppState, UserIdExtractor};
use rustycog::permission::{InMemoryPermissionChecker, PermissionChecker};
use sea_orm::DatabaseConnection;

/// Host-injected outbound adapters for Lazaret (ADR-0104). `Default` = HTTP clients.
#[derive(Clone, Default)]
pub struct LazaretOutboundOverrides {
    /// Manifesto binding-grant snapshots. `None` → HTTP.
    pub binding_grant_snapshots: Option<Arc<dyn BindingGrantSnapshotPort>>,
}

/// Application context for standalone and monolith embedding.
pub struct Application {
    /// Loaded configuration.
    pub config: AppConfig,
    /// HTTP application state.
    pub state: AppState,
    /// Readiness probe (`GET /ready`).
    pub readiness: Arc<ReadinessProbe>,
    /// Workload identity (enroll/session).
    pub identity: Arc<IdentityService>,
    /// Live Manifesto grant consult (no HTTP call until [`GrantService::authorize`]).
    pub grant_service: Arc<GrantService>,
    invoke: Arc<InvokeService>,
    session_service: Arc<RuntimeSessionService>,
    /// Closed at every process start. Only the authenticated local maintenance
    /// runner may reconcile it; no HTTP flag, empty index or persistent seal opens it.
    pub runtime_cutover_guard: Option<Arc<RuntimeCutoverGuard>>,
    /// Single-use operator nonce registry when cluster workload attestation is active.
    pub operator_nonces: Option<Arc<dyn EnrollmentNonceRegistrar>>,
    operator_peer_san: String,
    kv_event_consumer: Option<Arc<KvPurgeEventConsumer>>,
}

impl Application {
    /// Wire pool, empty command registry, JWT extractor, deny-all checker, identity service.
    ///
    /// # Errors
    ///
    /// Returns an error if database, auth, identity, KV, or queue setup fails.
    pub async fn new(
        config: AppConfig,
        overrides: LazaretOutboundOverrides,
    ) -> Result<Self, Error> {
        tracing::info!("Initializing Lazaret application...");
        let run_env = std::env::var("RUN_ENV").ok();
        config
            .validate_for_env(run_env.as_deref())
            .map_err(|msg| anyhow::anyhow!("Lazaret hardened startup check failed: {msg}"))?;
        let injected_snapshots = overrides.binding_grant_snapshots;

        let db = DbConnectionPool::new(&config.database).await?;
        let db_write = db.get_write_connection();
        let kv_conn = db_write.clone();
        let runtime = build_runtime_admission(&config, db_write.clone()).await?;

        let command_registry = empty_command_registry();
        let command_service = Arc::new(GenericCommandService::new(Arc::new(command_registry)));

        let user_id_extractor = UserIdExtractor::new(config.auth.clone())
            .map_err(|e| anyhow::anyhow!("Invalid auth configuration: {e}"))?;

        // No OpenFGA type this slice. Deny-all checker satisfies `AppState::new`.
        let permission_checker: Arc<dyn PermissionChecker> =
            Arc::new(InMemoryPermissionChecker::new());

        let state = AppState::new(command_service, user_id_extractor, permission_checker);
        let (snapshots, _) = resolve_binding_grant_snapshots(&config, injected_snapshots)?;
        let (mut identity, ca) =
            build_identity_service(&config.identity, snapshots.clone(), &kv_conn)
                .map_err(|e| anyhow::anyhow!("Invalid identity configuration: {e}"))?;
        let operator_peer_san = resolve_operator_peer_san()?;
        let durable_nonces: Arc<dyn NonceStore> =
            Arc::new(PostgresOperatorNonceStore::from_arc(&kv_conn));
        let operator_nonces =
            if let Some((attestor, nonces)) = resolve_workload_attestor_from_env(durable_nonces)? {
                Arc::get_mut(&mut identity)
                    .ok_or_else(|| anyhow::anyhow!("identity_shared_before_attestor_install"))?
                    .install_attestor(attestor)?;
                Some(nonces)
            } else {
                None
            };
        Arc::get_mut(&mut identity)
            .ok_or_else(|| anyhow::anyhow!("identity_shared_before_guard_install"))?
            .install_legacy_admission_guard(runtime.admission.clone())?;
        let session_service = Arc::new(RuntimeSessionService::new(
            identity.clone(),
            runtime.store,
            Arc::new(RuntimeIdentityAuthority::new(runtime.control)),
            runtime.admission.clone(),
        ));
        ensure_boot_tls(&ca, &config.server)
            .map_err(|e| anyhow::anyhow!("Invalid TLS material: {e}"))?;
        let grant_service = Arc::new(GrantService::new(snapshots));
        let kv = build_platform_kv(&config, &kv_conn)?;
        let secrets = build_secret_resolver(&config)?;
        let connectors = build_named_connectors(&config)?;
        let kv_event_consumer =
            maybe_kv_event_consumer(&config.queue, kv.clone(), identity.enrollment_store()).await?;
        let invoke = Arc::new(
            InvokeService::try_new_with_locator(
                identity.clone(),
                grant_service.clone(),
                kv,
                secrets,
                connectors,
                plugin_endpoint_locator(&config)?,
            )
            .map_err(|e| anyhow::anyhow!("Failed to initialize Lazaret invoke service: {e}"))?
            .with_legacy_admission_guard(runtime.admission),
        );
        let readiness = build_readiness(
            db_write,
            kv_event_consumer.as_ref(),
            runtime.cutover.as_ref(),
        );

        tracing::info!("Lazaret application initialized successfully");

        Ok(Self {
            config,
            state,
            readiness,
            identity,
            grant_service,
            invoke,
            session_service,
            runtime_cutover_guard: runtime.cutover,
            operator_nonces,
            operator_peer_san,
            kv_event_consumer,
        })
    }

    /// Start the HTTP server (prefixed router), plus the KV consumer when the queue is live.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP server or a background task fails.
    pub async fn run(self, server_config: ServerConfig) -> Result<(), Error> {
        let background_tasks = self.start_background_tasks();
        if background_tasks.is_empty() {
            tracing::info!("Starting Lazaret HTTP server...");
            return security_invariants::serve_hardened_router_with_profile(
                self.prefixed_router(),
                server_config,
                security_invariants::TlsPolicyProfile::TlsOptionalClientCert,
            )
            .await;
        }

        run_http_with_background(self, server_config, background_tasks).await
    }

    /// Unprefixed router for monolith `.nest`.
    pub fn router(&self) -> Router {
        let mut inner = attach_ready(
            create_router(
                self.state.clone(),
                self.identity.clone(),
                self.invoke.clone(),
            ),
            self.readiness.clone(),
        );
        if let Some(nonces) = &self.operator_nonces {
            inner = with_operator_nonces(inner, nonces.clone(), &self.operator_peer_san);
        }
        with_runtime_session(inner, self.session_service.clone())
    }

    /// Router nested under `SERVICE_PREFIX` for standalone/IT only.
    ///
    /// The monolith must call [`Self::router`] then nest the prefix once.
    /// Nesting this router again yields `/lazaret/lazaret` (tests assert 404).
    pub fn prefixed_router(&self) -> Router {
        Router::new().nest(SERVICE_PREFIX, self.router())
    }

    /// Shared readiness probe.
    #[must_use]
    pub fn readiness(&self) -> Arc<ReadinessProbe> {
        self.readiness.clone()
    }

    /// KV purge consumer when `queue.enabled` and the factory is not a no-op.
    #[must_use]
    pub fn start_background_tasks(&self) -> Vec<tokio::task::JoinHandle<anyhow::Result<()>>> {
        let Some(consumer) = self.kv_event_consumer.clone() else {
            return Vec::new();
        };
        if consumer.is_noop() {
            return Vec::new();
        }
        let handler = consumer.handler();
        vec![tokio::spawn(async move {
            consumer
                .start(handler)
                .await
                .map_err(|e| anyhow::anyhow!("Lazaret KV event consumer failed: {e}"))
        })]
    }

    /// Stop the KV purge consumer when it was wired.
    pub async fn stop_background_tasks(&self) {
        if let Some(consumer) = &self.kv_event_consumer {
            if let Err(e) = consumer.stop().await {
                tracing::error!("Failed to stop Lazaret KV event consumer: {e}");
            }
        }
    }
}

struct RuntimeSetup {
    store: Arc<dyn RuntimeStore>,
    control: Arc<dyn RuntimeControlPort>,
    admission: Arc<dyn RuntimeAdmissionGuard>,
    cutover: Option<Arc<RuntimeCutoverGuard>>,
}

async fn build_runtime_admission(
    config: &AppConfig,
    db: Arc<DatabaseConnection>,
) -> Result<RuntimeSetup, Error> {
    let store: Arc<dyn RuntimeStore> = Arc::new(PostgresRuntimeStore::new(db));
    // A missing/unavailable directory is never converted to an empty one.
    let installed = store
        .has_cutover_fences()
        .await
        .map_err(|_| anyhow::anyhow!("runtime_directory_unavailable"))?;
    if !config.runtime.enabled {
        if installed {
            anyhow::bail!("runtime_disabled_with_existing_cutover");
        }
        return Ok(RuntimeSetup {
            store: store.clone(),
            control: Arc::new(DisabledRuntimeControl),
            admission: Arc::new(LegacyDirectoryGuard::new(store)),
            cutover: None,
        });
    }
    let identity_path = config.runtime.client_identity_pem_path.clone();
    let identity_pem = tokio::task::spawn_blocking(move || std::fs::read(identity_path))
        .await
        .map_err(|_| anyhow::anyhow!("runtime_client_identity_unavailable"))?
        .map_err(|_| anyhow::anyhow!("runtime_client_identity_unavailable"))?;
    let server_ca_path = config.runtime.server_ca_pem_path.clone();
    let server_ca_pem = tokio::task::spawn_blocking(move || std::fs::read(server_ca_path))
        .await
        .map_err(|_| anyhow::anyhow!("runtime_server_ca_unavailable"))?
        .map_err(|_| anyhow::anyhow!("runtime_server_ca_unavailable"))?;
    let identity = reqwest::Identity::from_pem(&identity_pem)
        .map_err(|_| anyhow::anyhow!("runtime_client_identity_invalid"))?;
    let server_ca = reqwest::Certificate::from_pem(&server_ca_pem)
        .map_err(|_| anyhow::anyhow!("runtime_server_ca_invalid"))?;
    let control: Arc<dyn RuntimeControlPort> = Arc::new(
        HttpRuntimeControl::new(&config.runtime.manifesto_base_url, identity, server_ca)
            .map_err(|code| anyhow::anyhow!("runtime_control_configuration_invalid: {code:?}"))?,
    );
    let guard = Arc::new(RuntimeCutoverGuard::new(store.clone(), control.clone()));
    Ok(RuntimeSetup {
        store,
        control,
        admission: guard.clone(),
        cutover: Some(guard),
    })
}

/// Resolve Manifesto binding-grant snapshots (ADR-0104).
///
/// Without injection → HTTP adapter. With setter → injected capability (`InProcess`).
///
/// Returns `(client, used_injected)` so unit tests can prove the transport choice.
pub(crate) fn resolve_binding_grant_snapshots(
    config: &AppConfig,
    injected: Option<Arc<dyn BindingGrantSnapshotPort>>,
) -> Result<(Arc<dyn BindingGrantSnapshotPort>, bool), Error> {
    if let Some(snapshots) = injected {
        return Ok((snapshots, true));
    }
    let http = Arc::new(
        HttpBindingGrantClient::from_config(&config.manifesto_service)
            .map_err(|e| anyhow::anyhow!("Invalid Manifesto service configuration: {e}"))?,
    ) as Arc<dyn BindingGrantSnapshotPort>;
    Ok((http, false))
}

/// Application builder for Lazaret.
pub struct AppBuilder {
    config: AppConfig,
    overrides: LazaretOutboundOverrides,
}

impl AppBuilder {
    /// Create a new app builder (default outbound transport = HTTP).
    #[must_use]
    pub const fn new(config: AppConfig) -> Self {
        Self {
            config,
            overrides: LazaretOutboundOverrides {
                binding_grant_snapshots: None,
            },
        }
    }

    /// Replace the outbound-overrides bag (monolith host API, ADR-0104).
    #[must_use]
    pub fn with_outbound(mut self, bag: LazaretOutboundOverrides) -> Self {
        self.overrides = bag;
        self
    }

    /// Inject an `InProcess` (or test) binding-grant snapshot port.
    ///
    /// Sugar over [`Self::with_outbound`]: writes `binding_grant_snapshots`.
    #[must_use]
    pub fn with_binding_grant_snapshots(
        mut self,
        snapshots: Arc<dyn BindingGrantSnapshotPort>,
    ) -> Self {
        self.overrides.binding_grant_snapshots = Some(snapshots);
        self
    }

    /// Build the application.
    ///
    /// # Errors
    ///
    /// Returns an error if application initialization fails.
    pub async fn build(self) -> Result<Application, anyhow::Error> {
        Application::new(self.config, self.overrides).await
    }
}

fn ensure_boot_tls(ca: &PlatformInternalCa, server: &ServerConfig) -> Result<(), IdentityError> {
    if !server.tls_enabled {
        return Ok(());
    }
    ca.ensure_server_leaf(
        Path::new(&server.tls_cert_path),
        Path::new(&server.tls_key_path),
    )?;
    if !server.tls_client_ca_path.trim().is_empty() {
        ca.write_trust_anchor(Path::new(&server.tls_client_ca_path))?;
    }
    Ok(())
}

fn build_platform_kv(
    config: &AppConfig,
    kv_conn: &Arc<DatabaseConnection>,
) -> Result<Arc<dyn AsyncKvStore>, Error> {
    let hardened = security_invariants::is_hardened_process_env();
    build_platform_kv_for_env(config, kv_conn, hardened)
}

fn build_platform_kv_for_env(
    config: &AppConfig,
    kv_conn: &Arc<DatabaseConnection>,
    explicit_hardened: bool,
) -> Result<Arc<dyn AsyncKvStore>, Error> {
    if config.kv.backend.eq_ignore_ascii_case("redis") {
        let url = config.redis.url()?;
        let password = config
            .redis
            .read_password()
            .map_err(|e| anyhow::anyhow!("Redis KV password: {e}"))?;
        let has_ca = config
            .redis
            .tls_ca_cert_path
            .as_deref()
            .is_some_and(|p| !p.as_os_str().is_empty());
        let env_label = if explicit_hardened {
            Some("production")
        } else {
            Some("development")
        };
        security_invariants::StartupChecklist::new("lazaret-redis-kv", env_label)
            .rule_redis_tls("Lazaret Redis KV", &url, has_ca, password.is_some())
            .enforce()?;
        let username = config.redis.username.clone();
        let store = config
            .redis
            .tls_ca_cert_path
            .as_deref()
            .map_or_else(
                || RedisKvStore::connect_with_auth(&url, username.clone(), password.clone()),
                |ca_path| {
                    RedisKvStore::connect_tls_with_auth(
                        &url,
                        ca_path,
                        username.clone(),
                        password.clone(),
                    )
                },
            )
            .map_err(|e| anyhow::anyhow!("Redis KV: {e}"))?;
        Ok(Arc::new(store))
    } else {
        Ok(Arc::new(PostgresKvStore::from_arc(kv_conn)))
    }
}

fn build_secret_resolver(config: &AppConfig) -> Result<Arc<dyn SecretResolver>, Error> {
    let hardened = security_invariants::is_hardened_process_env();
    build_secret_resolver_for_env(config, hardened)
}

fn build_secret_resolver_for_env(
    config: &AppConfig,
    explicit_hardened: bool,
) -> Result<Arc<dyn SecretResolver>, Error> {
    if config.vault.base_url.is_empty() {
        return Ok(Arc::new(DeniedSecretResolver));
    }
    if let Some(token_file) = &config.vault.token_file {
        return Ok(Arc::new(
            VaultHttpSecretResolver::with_token_file(
                config.vault.base_url.clone(),
                token_file.clone(),
                config.vault.mount.clone(),
                config.vault.ca_cert_path.as_deref(),
            )
            .map_err(|e| anyhow::anyhow!("Vault resolver: {e}"))?,
        ));
    }
    if explicit_hardened {
        anyhow::bail!(
            "Lazaret Vault resolver requires vault.token_file for rotated leases in hardened runtime"
        );
    }
    Ok(Arc::new(
        VaultHttpSecretResolver::with_ca_bundle(
            config.vault.base_url.clone(),
            config.vault.token.clone(),
            config.vault.mount.clone(),
            config.vault.ca_cert_path.as_deref(),
        )
        .map_err(|e| anyhow::anyhow!("Vault resolver: {e}"))?,
    ))
}

fn build_named_connectors(config: &AppConfig) -> Result<Arc<NamedConnectorProxy>, Error> {
    let entries: Vec<(String, String, Vec<String>)> = config
        .connectors
        .iter()
        .map(|entry| {
            (
                entry.name.clone(),
                entry.url.clone(),
                entry.allowed_secret_prefixes.clone(),
            )
        })
        .collect();
    NamedConnectorProxy::new(ConnectorRegistry::from_scoped_entries(&entries))
        .map(Arc::new)
        .map_err(|e| anyhow::anyhow!("Connector proxy: {e}"))
}

fn plugin_endpoint_locator(config: &AppConfig) -> Result<Arc<dyn PluginEndpointLocator>, Error> {
    if config.plugin_hop.use_dns_formula {
        config.plugin_hop.validate().map_err(anyhow::Error::msg)?;
        return Ok(Arc::new(NamespacedDigestDnsPluginLocator::try_new(
            config.plugin_hop.namespace.clone(),
        )?));
    }
    let url = config.plugin_hop.endpoint_url.trim();
    if url.is_empty() {
        Ok(Arc::new(EmptyPluginLocator))
    } else {
        Ok(Arc::new(StaticPluginLocator::new(url.to_owned())))
    }
}

/// Wire the dedicated KV-events consumer when the queue is enabled and live.
///
/// # Errors
///
/// Returns an error if the rustycog consumer factory fails.
async fn maybe_kv_event_consumer(
    queue: &QueueConfig,
    kv: Arc<dyn AsyncKvStore>,
    enrollments: Arc<dyn EnrollmentStore>,
) -> Result<Option<Arc<KvPurgeEventConsumer>>, Error> {
    if !queue.is_enabled() {
        return Ok(None);
    }
    let consumer = KvPurgeEventConsumer::new(queue, kv, enrollments)
        .await
        .map_err(|e| anyhow::anyhow!("KV event consumer: {e}"))?;
    // Keep no-op so `/ready` can surface `Degraded` (factory_fallback_noop), like Manifesto.
    Ok(Some(Arc::new(consumer)))
}

fn build_readiness(
    db_write: Arc<DatabaseConnection>,
    consumer: Option<&Arc<KvPurgeEventConsumer>>,
    runtime: Option<&Arc<RuntimeCutoverGuard>>,
) -> Arc<ReadinessProbe> {
    let mut probe = ReadinessProbe::new("lazaret")
        .with_database(db_write)
        .with_publisher(ComponentStatus::Disabled, None);
    if let Some(guard) = runtime {
        probe = probe.with_liveness("runtime_bootstrap", guard.readiness_liveness());
        // No runtime deployment is Ready merely because its cutover directory
        // reconciled. The concrete signing provider awaits the ratified §13.6
        // lifecycle; replace this closed check only when that provider is wired.
        probe = probe.with_liveness(
            "runtime_signing_provider",
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
    }
    match consumer {
        Some(consumer) if consumer.is_noop() => {
            probe = probe.with_consumer(consumer.transport_status().clone(), None);
        }
        Some(consumer) => {
            probe =
                probe.with_consumer(consumer.transport_status().clone(), Some(consumer.inner()));
        }
        None => {
            probe = probe.with_consumer(ComponentStatus::Disabled, None);
        }
    }
    Arc::new(probe)
}

/// Serve HTTP alongside background tasks (standalone `queue.enabled = true`).
///
/// # Errors
///
/// Returns an error if the HTTP server or a background task fails.
async fn run_http_with_background(
    app: Application,
    server_config: ServerConfig,
    background_tasks: Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
) -> Result<(), Error> {
    let mut server_handle = {
        let router = app.prefixed_router();
        let server_config = server_config.clone();
        tokio::spawn(async move {
            security_invariants::serve_hardened_router_with_profile(
                router,
                server_config,
                security_invariants::TlsPolicyProfile::TlsOptionalClientCert,
            )
            .await
            .map_err(|e| anyhow::anyhow!("HTTP server failed: {e}"))
        })
    };

    let mut background_handle = tokio::spawn(async move {
        let mut join_set = tokio::task::JoinSet::new();
        for task in background_tasks {
            join_set.spawn(async move {
                task.await
                    .map_err(|error| anyhow::anyhow!("Lazaret background task panicked: {error}"))?
            });
        }
        while let Some(result) = join_set.join_next().await {
            result.map_err(|error| {
                anyhow::anyhow!("Lazaret background task monitor panicked: {error}")
            })??;
        }
        Ok::<(), Error>(())
    });

    tracing::info!("Starting Lazaret HTTP server and background tasks");
    let shutdown_result: Result<(), Error> = tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Shutdown signal received; stopping Lazaret runtime");
            Ok(())
        }
        result = &mut background_handle => {
            match result {
                Ok(Ok(())) => {
                    tracing::info!("Lazaret background tasks completed");
                    Ok(())
                }
                Ok(Err(error)) => Err(error),
                Err(error) => Err(anyhow::anyhow!("Lazaret background supervisor task panicked: {error}")),
            }
        }
        result = &mut server_handle => {
            match result {
                Ok(Ok(())) => {
                    tracing::info!("HTTP server completed");
                    Ok(())
                }
                Ok(Err(error)) => Err(error),
                Err(error) => Err(anyhow::anyhow!("HTTP server task panicked: {error}")),
            }
        }
    };

    app.stop_background_tasks().await;
    if !background_handle.is_finished() {
        background_handle.abort();
    }
    if !server_handle.is_finished() {
        server_handle.abort();
    }
    let _ = background_handle.await;
    let _ = server_handle.await;
    shutdown_result
}

const DEFAULT_ATTESTATION_API_VERSION: &str = "authentication.k8s.io/v1";
const DEFAULT_ATTESTATION_POD_UID_KEY: &str = "authentication.kubernetes.io/pod-uid";

use security_invariants::is_hardened_runtime;

fn resolve_operator_peer_san() -> Result<String, Error> {
    let configured = std::env::var("LAZARET_OPERATOR_PEER_SAN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_OPERATOR_PEER_SAN.to_owned());
    if configured.eq_ignore_ascii_case("envoy-mesh") {
        anyhow::bail!("LAZARET_OPERATOR_PEER_SAN must not allow envoy-mesh");
    }
    Ok(configured)
}

type AttestorBundle = Option<(Arc<dyn WorkloadAttestor>, Arc<dyn EnrollmentNonceRegistrar>)>;

fn resolve_workload_attestor_from_env(
    nonces: Arc<dyn NonceStore>,
) -> Result<AttestorBundle, Error> {
    let run_env = std::env::var("RUN_ENV").ok();
    let review_url = std::env::var("LAZARET_ATTESTATION_TOKEN_REVIEW_URL").ok();
    let namespace = std::env::var("LAZARET_ATTESTATION_NAMESPACE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "apparatus-plugins".to_owned());
    let expected_sa = std::env::var("LAZARET_ATTESTATION_SERVICE_ACCOUNT")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let token_file = std::env::var("LAZARET_ATTESTATION_BEARER_TOKEN_FILE")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let inline_token = std::env::var("LAZARET_ATTESTATION_BEARER_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let ca_file = std::env::var("LAZARET_ATTESTATION_CA_FILE")
        .ok()
        .filter(|v| !v.trim().is_empty());
    build_workload_attestor_with_store(
        &AttestorInputs {
            run_env: run_env.as_deref(),
            review_url: review_url.as_deref(),
            namespace: &namespace,
            expected_service_account: expected_sa.as_deref(),
            token_file: token_file.as_deref(),
            inline_bearer_token: inline_token.as_deref(),
            ca_file: ca_file.as_deref(),
        },
        nonces,
    )
}

struct AttestorInputs<'a> {
    run_env: Option<&'a str>,
    review_url: Option<&'a str>,
    namespace: &'a str,
    expected_service_account: Option<&'a str>,
    token_file: Option<&'a str>,
    inline_bearer_token: Option<&'a str>,
    ca_file: Option<&'a str>,
}

#[cfg(test)]
fn resolve_attestation_bearer(
    token_file: Option<&str>,
    inline_token: Option<&str>,
) -> Result<Option<String>, Error> {
    if let Some(path) = token_file.map(str::trim).filter(|p| !p.is_empty()) {
        let contents = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("Failed to read Lazaret attestation token file: {e}"))?;
        return Ok(Some(contents.trim().to_owned()));
    }
    Ok(inline_token.map(|v| v.trim().to_owned()))
}

#[cfg(test)]
fn build_workload_attestor(
    run_env: Option<&str>,
    review_url: Option<&str>,
    namespace: &str,
    expected_service_account: Option<&str>,
    bearer_token: Option<&str>,
    ca_file: Option<&str>,
) -> Result<AttestorBundle, Error> {
    build_workload_attestor_with_store(
        &AttestorInputs {
            run_env,
            review_url,
            namespace,
            expected_service_account,
            token_file: None,
            inline_bearer_token: bearer_token,
            ca_file,
        },
        Arc::new(OperatorNonceStore::new()),
    )
}

fn build_workload_attestor_with_store(
    inputs: &AttestorInputs<'_>,
    nonces: Arc<dyn NonceStore>,
) -> Result<AttestorBundle, Error> {
    let hardened = is_hardened_runtime(inputs.run_env);
    let Some(url) = inputs.review_url.map(str::trim).filter(|v| !v.is_empty()) else {
        if hardened {
            anyhow::bail!(
                "Lazaret requires LAZARET_ATTESTATION_TOKEN_REVIEW_URL in production/staging"
            );
        }
        return Ok(None);
    };
    if hardened
        && inputs
            .expected_service_account
            .is_none_or(|sa| sa.trim().is_empty())
    {
        anyhow::bail!("Lazaret requires LAZARET_ATTESTATION_SERVICE_ACCOUNT in production/staging");
    }
    let mut client_builder = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5));
    if let Some(path) = inputs.ca_file {
        let pem = std::fs::read(path)
            .map_err(|e| anyhow::anyhow!("Failed to read Lazaret attestation CA: {e}"))?;
        let cert = reqwest::Certificate::from_pem(&pem)
            .map_err(|e| anyhow::anyhow!("Invalid Lazaret attestation CA PEM: {e}"))?;
        client_builder = client_builder
            .tls_built_in_root_certs(false)
            .add_root_certificate(cert);
    }
    let client = client_builder
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build Lazaret TokenReview HTTP client: {e}"))?;
    let api_version = std::env::var("LAZARET_ATTESTATION_API_VERSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ATTESTATION_API_VERSION.to_owned());
    let pod_uid_key = std::env::var("LAZARET_ATTESTATION_POD_UID_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ATTESTATION_POD_UID_KEY.to_owned());
    let reviewer_client =
        if let Some(path) = inputs.token_file.map(str::trim).filter(|p| !p.is_empty()) {
            HttpTokenReviewClient::new_with_token_file(
                url,
                api_version,
                pod_uid_key,
                std::path::PathBuf::from(path),
                client,
            )
            .map_err(|e| anyhow::anyhow!("Invalid Lazaret TokenReview token-file config: {e}"))?
        } else {
            let token = inputs
                .inline_bearer_token
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("Lazaret attestation requires a TokenReview bearer token")
                })?;
            HttpTokenReviewClient::new(url, api_version, pod_uid_key, token, client)
                .map_err(|e| anyhow::anyhow!("Invalid Lazaret TokenReview client config: {e}"))?
        };
    let reviewer = Arc::new(reviewer_client);
    let registrar: Arc<dyn EnrollmentNonceRegistrar> = nonces.clone();
    let mut cluster_attestor =
        ClusterWorkloadAttestor::with_nonce_store(inputs.namespace.to_owned(), reviewer, nonces);
    if let Some(sa) = inputs.expected_service_account {
        cluster_attestor = cluster_attestor.with_expected_service_account(sa);
    }
    let attestor: Arc<dyn WorkloadAttestor> = Arc::new(cluster_attestor);
    Ok(Some((attestor, registrar)))
}

#[cfg(test)]
mod resolve_binding_grant_tests {
    use super::*;
    use async_trait::async_trait;
    use lazaret_domain::{BindingGrantSnapshot, GrantFetchError};
    use uuid::Uuid;

    struct CapturingGrantPort;

    #[async_trait]
    impl BindingGrantSnapshotPort for CapturingGrantPort {
        async fn fetch(
            &self,
            _project_id: Uuid,
            _component_id: Uuid,
            _principal: Option<Uuid>,
        ) -> Result<BindingGrantSnapshot, GrantFetchError> {
            unreachable!("resolver test must not call fetch")
        }
    }

    fn minimal_config() -> AppConfig {
        AppConfig::default()
    }

    #[test]
    fn without_injection_builds_http_client() {
        let config = minimal_config();
        let (client, used_injected) =
            resolve_binding_grant_snapshots(&config, None).expect("http client builds");
        assert!(!used_injected, "default transport must be HTTP");
        let injected: Arc<dyn BindingGrantSnapshotPort> = Arc::new(CapturingGrantPort);
        let (resolved, injected_flag) =
            resolve_binding_grant_snapshots(&config, Some(injected.clone())).expect("inject");
        assert!(injected_flag);
        assert!(Arc::ptr_eq(&resolved, &injected));
        assert!(!Arc::ptr_eq(&client, &resolved));
    }

    #[test]
    fn with_injection_uses_provided_client_not_http() {
        let config = minimal_config();
        let injected: Arc<dyn BindingGrantSnapshotPort> = Arc::new(CapturingGrantPort);
        let (resolved, used_injected) =
            resolve_binding_grant_snapshots(&config, Some(injected.clone())).expect("inject");
        assert!(used_injected);
        assert!(
            Arc::ptr_eq(&resolved, &injected),
            "injected client must be the one threaded into the bundle"
        );
    }

    #[test]
    fn workload_attestor_fails_closed_in_production_and_wires_https_reviewer() {
        assert!(
            build_workload_attestor(None, None, "apparatus-plugins", None, None, None).is_err(),
            "unset RUN_ENV must fail closed"
        );
        for env in ["production", "staging", "preprod", "prod-eu", "", "   "] {
            assert!(
                build_workload_attestor(Some(env), None, "apparatus-plugins", None, None, None,)
                    .is_err(),
                "non-local RUN_ENV={env:?} must fail closed"
            );
        }
        assert_eq!(DEFAULT_ATTESTATION_API_VERSION, "authentication.k8s.io/v1");
        assert_eq!(
            DEFAULT_ATTESTATION_POD_UID_KEY,
            "authentication.kubernetes.io/pod-uid"
        );
        assert!(
            build_workload_attestor(Some("test"), None, "apparatus-plugins", None, None, None,)
                .expect("test allows omitted attestor")
                .is_none()
        );
        assert!(build_workload_attestor(
            Some("production"),
            Some("http://insecure.local/tokenreviews"),
            "apparatus-plugins",
            None,
            Some("cluster-review-token-fixture"),
            None,
        )
        .is_err());
        let wired = build_workload_attestor(
            Some("production"),
            Some("https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"),
            "apparatus-plugins",
            Some("plugin-runner"),
            Some("cluster-review-token-fixture"),
            None,
        )
        .expect("https attestor builds");
        assert!(wired.is_some());
        assert!(build_workload_attestor(
            Some("production"),
            Some("https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"),
            "apparatus-plugins",
            None,
            None,
            None,
        )
        .is_err());
        assert!(build_workload_attestor(
            Some("production"),
            Some("https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"),
            "apparatus-plugins",
            None,
            Some("cluster-review-token-fixture"),
            Some("/nonexistent/lazaret-ca-bundle.pem"),
        )
        .is_err());
    }

    #[test]
    fn workload_attestor_loads_token_file_and_validates_ca_bundle() {
        let dir = std::env::temp_dir().join(format!("lazaret-att-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let token_path = dir.join("bearer.txt");
        std::fs::write(&token_path, "  file-review-fixture  \n").expect("write bearer");
        assert_eq!(
            resolve_attestation_bearer(token_path.to_str(), None).expect("bearer file"),
            Some("file-review-fixture".to_owned())
        );
        assert!(resolve_attestation_bearer(Some("/nonexistent/bearer.txt"), None).is_err());
        assert_eq!(
            resolve_attestation_bearer(None, Some(" inline ")).expect("inline"),
            Some("inline".to_owned())
        );

        let bad_ca = dir.join("bad-ca.pem");
        std::fs::write(&bad_ca, "not-a-pem").expect("write bad ca");
        assert!(build_workload_attestor(
            Some("production"),
            Some("https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"),
            "apparatus-plugins",
            None,
            Some("cluster-review-token-fixture"),
            bad_ca.to_str(),
        )
        .is_err());

        let valid_ca = dir.join("ca.pem");
        let ca_pem = lazaret_infra::PlatformInternalCa::new()
            .expect("test ca")
            .cert_pem();
        std::fs::write(&valid_ca, ca_pem).expect("write valid ca");
        assert!(build_workload_attestor(
            Some("production"),
            Some("https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"),
            "apparatus-plugins",
            Some("plugin-runner"),
            Some("cluster-review-token-fixture"),
            valid_ca.to_str(),
        )
        .expect("valid ca attestor")
        .is_some());
        assert!(build_workload_attestor_with_store(
            &AttestorInputs {
                run_env: Some("production"),
                review_url: Some(
                    "https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"
                ),
                namespace: "apparatus-plugins",
                expected_service_account: Some("plugin-runner"),
                token_file: token_path.to_str(),
                inline_bearer_token: None,
                ca_file: valid_ca.to_str(),
            },
            Arc::new(OperatorNonceStore::new()),
        )
        .expect("token-file attestor")
        .is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_named_connectors_wires_operator_secret_allowlists() {
        let mut config = minimal_config();
        config.connectors = vec![lazaret_configuration::ConnectorEntry {
            name: "docs".to_owned(),
            url: "https://docs.example.test".to_owned(),
            allowed_secret_prefixes: vec!["ops/docs/".to_owned()],
        }];
        let proxy = build_named_connectors(&config).expect("connector proxy");
        assert!(proxy
            .registry()
            .authorize_secret("docs", "bind-1", "ops/docs/api")
            .is_ok());
        assert!(proxy
            .registry()
            .authorize_secret("docs", "bind-1", "ops/other/api")
            .is_err());
    }

    #[test]
    fn build_platform_kv_and_secret_resolver_wire_redis_auth_and_vault_token_file() {
        let dir = std::env::temp_dir().join(format!("lazaret-kv-vault-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pw_file = dir.join("redis.pw");
        std::fs::write(&pw_file, "acl-pw-fixture\n").unwrap();
        let tok_file = dir.join("vault.tok");
        std::fs::write(&tok_file, "vault-tok-fixture\n").unwrap();
        let ca_file = dir.join("ca.pem");
        let ca_pem = lazaret_infra::PlatformInternalCa::new()
            .expect("test ca")
            .cert_pem();
        std::fs::write(&ca_file, ca_pem).unwrap();

        let conn = Arc::new(DatabaseConnection::default());
        let mut cfg = minimal_config();
        assert!(build_platform_kv(&cfg, &conn).is_ok());

        cfg.kv.backend = "redis".to_owned();
        assert!(build_platform_kv_for_env(&cfg, &conn, true).is_err());
        cfg.redis.username = Some("svc_lazaret".to_owned());
        cfg.redis.password_file = Some(pw_file);
        assert!(build_platform_kv_for_env(&cfg, &conn, true).is_err());
        assert!(build_platform_kv(&cfg, &conn).is_ok());

        cfg.redis.tls_enabled = true;
        assert!(build_platform_kv_for_env(&cfg, &conn, true).is_err());
        cfg.redis.tls_ca_cert_path = Some(ca_file.clone());
        assert!(build_platform_kv_for_env(&cfg, &conn, true).is_ok());
        assert!(build_platform_kv(&cfg, &conn).is_ok());

        assert!(build_secret_resolver(&cfg).is_ok());
        cfg.vault.base_url = "https://openbao.local:8443".to_owned();
        cfg.vault.token_file = Some(tok_file.clone());
        assert!(build_secret_resolver(&cfg).is_ok());
        cfg.vault.token_file = None;
        cfg.vault.token = "dev-inline-token".to_owned();
        assert!(build_secret_resolver_for_env(&cfg, true).is_err());
        assert!(build_secret_resolver(&cfg).is_ok());
        cfg.vault.ca_cert_path = Some("/nonexistent/vault-ca.pem".to_owned());
        assert!(build_secret_resolver(&cfg).is_err());
        cfg.vault.token_file = Some(dir.join("missing.tok"));
        assert!(build_secret_resolver(&cfg).is_err());
        cfg.redis.password_file = Some(dir.join("missing.pw"));
        assert!(build_platform_kv(&cfg, &conn).is_err());
        assert!(build_workload_attestor_with_store(
            &AttestorInputs {
                run_env: Some("production"),
                review_url: Some(
                    "https://apiserver.cluster.local/apis/authentication/v1/tokenreviews"
                ),
                namespace: "apparatus-plugins",
                expected_service_account: Some("plugin-runner"),
                token_file: tok_file.to_str(),
                inline_bearer_token: None,
                ca_file: ca_file.to_str(),
            },
            Arc::new(OperatorNonceStore::new()),
        )
        .expect("token-file attestor")
        .is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
