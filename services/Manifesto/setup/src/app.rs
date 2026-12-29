pub use manifesto_application::usecase::account_lifecycle::ProjectLifecycleUseCase;
pub use manifesto_domain::port::repository::account_lifecycle::{
    ProjectLifecycleError, ProjectPendingTransfer, ProjectResponsibilityItem,
};
pub use manifesto_domain::{
    DirectoryVerdict, MaterialPart, MaterialPurpose, OrgAdminCandidate, OrganizationDirectory,
    ProjectCustody, ProjectScope, PROJECT_CUSTODY_TIMEOUT,
};
use std::sync::Arc;

use axum::Router;

// Manifesto
use manifesto_application::organization_budget::SharedBudget;
use manifesto_application::{
    ComponentUseCaseImpl, ManifestoCommandRegistryFactory, MemberUseCaseImpl, ProjectAccess,
    ProjectUseCaseImpl,
};
use manifesto_configuration::AppConfig;
use manifesto_domain::service::{ComponentServiceImpl, MemberServiceImpl, ProjectServiceImpl};
use manifesto_http_server::{create_app_routes_with_private, create_router};
use manifesto_infra::organization_budget::Client as BudgetClient;
use manifesto_infra::{
    adapters::ComponentServiceClient,
    apparatus_runtime::InProcessApparatusRuntime,
    processors::ComponentStatusProcessor,
    repository::{
        ComponentReadRepositoryImpl, ComponentRepositoryImpl, ComponentWriteRepositoryImpl,
        MemberReadRepositoryImpl, MemberRepositoryImpl, MemberWriteRepositoryImpl,
        PermissionReadRepositoryImpl, ProjectMemberRolePermissionReadRepositoryImpl,
        ProjectMemberRolePermissionRepositoryImpl, ProjectMemberRolePermissionWriteRepositoryImpl,
        ProjectReadRepositoryImpl, ProjectRepositoryImpl, ProjectWriteRepositoryImpl,
        ResourceReadRepositoryImpl, ResourceRepositoryImpl, ResourceWriteRepositoryImpl,
        RolePermissionReadRepositoryImpl, RolePermissionRepositoryImpl,
        RolePermissionWriteRepositoryImpl,
    },
    ApparatusEventConsumer, ManifestoErrorMapper, OpenFgaOrgScopeLookup,
    ProjectAuthorizationUnitOfWorkImpl, SqlApparatusBindingSourceLookup, SqlBindingConsentWriter,
    SqlBindingGrantSnapshotReader,
};

// Rustycog
use readiness::{
    attach_ready, create_signaled_multi_queue_event_publisher, signal_queue_status,
    ComponentStatus, QueueRole, ReadinessProbe,
};
use rustycog::command::GenericCommandService;
use rustycog::config::{AuthConfig, JwtAuthConfig, ServerConfig};
use rustycog::core::error::DomainError;
use rustycog::db::DbConnectionPool;
use rustycog::events::EventPublisher;
use rustycog::http::{AppState, UserIdExtractor};
use rustycog::outbox::{OutboxConfig, OutboxDispatcher, OutboxRecorder};
use rustycog::permission::{
    CachedPermissionChecker, MetricsPermissionChecker, OpenFgaPermissionChecker, PermissionChecker,
};
use std::time::Duration;

// External
use crate::apparatus_runtime::{start_apparatus_runtime, ApparatusRuntimeHandle};
use anyhow::Error;

type EventPublisherSetup = (
    Arc<dyn EventPublisher<DomainError>>,
    ComponentStatus,
    Option<Arc<rustycog::events::ConcreteEventPublisher>>,
);

type AuthExtractors = (
    UserIdExtractor,
    Arc<UserIdExtractor>,
    Arc<rustycog::permission::PrincipalPolicy>,
);

type ApplicationUseCases = (
    Arc<dyn manifesto_application::ProjectUseCase>,
    Arc<dyn manifesto_application::ComponentUseCase>,
    Arc<dyn manifesto_application::MemberUseCase>,
    Option<Arc<ApparatusEventConsumer>>,
    ComponentStatus,
    Option<Arc<dyn manifesto_application::BindingGrantSnapshotReader>>,
    Option<manifesto_application::ProjectPublications>,
);

type DomainServices = (
    Arc<dyn manifesto_domain::service::ProjectService>,
    Arc<dyn manifesto_domain::service::ComponentService>,
    Arc<dyn manifesto_domain::service::MemberService>,
    Arc<dyn manifesto_domain::service::PermissionService>,
);

type RepositoryBundle = (
    Arc<ProjectRepositoryImpl>,
    Arc<ComponentRepositoryImpl>,
    Arc<MemberRepositoryImpl>,
    Arc<PermissionReadRepositoryImpl>,
    Arc<ResourceRepositoryImpl>,
    Arc<RolePermissionRepositoryImpl>,
    Arc<ProjectMemberRolePermissionRepositoryImpl>,
);

/// Build and run the Manifesto application - used for tests
///
/// # Errors
///
/// Returns an error if initialization or the HTTP server fails.
pub async fn build_and_run(
    config: AppConfig,
    server_config: ServerConfig,
    maybe_event_publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
) -> Result<(), Error> {
    let app = Application::new_with_maybe_event_publisher(config, maybe_event_publisher).await?;
    app.run(server_config).await
}

/// Outbound dependencies injected by a host.
#[derive(Default)]
pub struct ManifestoOutboundOverrides {
    /// Trusted host capability. Standalone clients use the private HTTPS profile.
    pub directory: Option<Arc<dyn OrganizationDirectory>>,
    /// Opaque protected records. An absent capability closes organization data use.
    pub custody: Option<Arc<dyn ProjectCustody>>,
}

/// Application context for dependency injection.
pub struct Application {
    organization_budget: SharedBudget,
    pub config: AppConfig,
    pub state: AppState,
    pub apparatus_event_consumer: Option<Arc<ApparatusEventConsumer>>,
    pub outbox_dispatcher: Arc<OutboxDispatcher<DomainError>>,
    pub apparatus_runtime: ApparatusRuntimeHandle,
    pub readiness: Arc<ReadinessProbe>,
    project_lifecycle: Arc<ProjectLifecycleUseCase>,
    /// Dedicated HS256 extractor for the binding grant snapshot GET.
    pub grant_snapshot_extractor: Arc<UserIdExtractor>,
    binding_grant_snapshots: Option<Arc<dyn manifesto_application::BindingGrantSnapshotReader>>,
    runtime_maintenance: crate::runtime_maintenance::RuntimeMaintenanceRunner,
    publications: Option<crate::custody_delivery::Dispatcher>,
    private_routes: Option<Router>,
    wake_publisher: Option<authorization_journal::wake::WakePublisher>,
    wake_subscriber: Option<Arc<authorization_journal::wake::WakeSubscriber>>,
    wake_shutdown: tokio::sync::watch::Sender<bool>,
}

impl Application {
    /// Create a new application instance with all dependencies
    ///
    /// # Errors
    ///
    /// Returns an error if the database, queues, auth, or `OpenFGA` wiring fails.
    pub async fn new(config: AppConfig) -> Result<Self, Error> {
        Self::new_with_maybe_event_publisher(config, None).await
    }

    /// Create a new application instance with an optional event publisher (for testing)
    ///
    /// # Errors
    ///
    /// Returns an error if the database, queues, auth, or `OpenFGA` wiring fails.
    pub async fn new_with_maybe_event_publisher(
        config: AppConfig,
        maybe_event_publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
    ) -> Result<Self, Error> {
        Box::pin(Self::new_with_runtime_maintenance(
            config,
            maybe_event_publisher,
            crate::runtime_maintenance::RuntimeMaintenanceOverrides::default(),
        ))
        .await
    }

    /// Explicit setup injection; there is no HTTP/body/queue route to these
    /// overrides and no default authenticated maintenance channel.
    ///
    /// # Errors
    /// Returns an error if database, maintenance trust, authentication,
    /// permissions, event transport, or application setup fails.
    pub async fn new_with_runtime_maintenance(
        config: AppConfig,
        maybe_event_publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
        maintenance: crate::runtime_maintenance::RuntimeMaintenanceOverrides,
    ) -> Result<Self, Error> {
        Self::with_outbound(
            config,
            maybe_event_publisher,
            maintenance,
            ManifestoOutboundOverrides::default(),
        )
        .await
    }

    /// # Errors
    /// Refuses unavailable directory peers and ordinary service startup errors.
    pub async fn with_outbound(
        config: AppConfig,
        maybe_event_publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
        maintenance: crate::runtime_maintenance::RuntimeMaintenanceOverrides,
        overrides: ManifestoOutboundOverrides,
    ) -> Result<Self, Error> {
        let client = BudgetClient::from_env().map_err(Error::msg)?;
        Box::pin(Self::with_organization_budget(
            config,
            maybe_event_publisher,
            maintenance,
            overrides,
            client,
        ))
        .await
    }

    /// Inject a service-scoped client without changing directory or workload policy.
    ///
    /// # Errors
    /// Refuses unavailable directory peers and ordinary service startup errors.
    pub async fn with_organization_budget(
        config: AppConfig,
        maybe_event_publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
        maintenance: crate::runtime_maintenance::RuntimeMaintenanceOverrides,
        overrides: ManifestoOutboundOverrides,
        client: BudgetClient,
    ) -> Result<Self, Error> {
        tracing::info!("Initializing Manifesto application...");
        let infra = prepare_manifesto_infra(&config, maintenance, overrides, client).await?;
        let directory = infra.peers.directory.clone();

        let (event_publisher, publisher_status, publisher_transport) =
            setup_publisher(&config, maybe_event_publisher).await?;
        let (user_id_extractor, grant_snapshot_extractor, principal_policy) =
            setup_auth_extractors(&config)?;
        let authz_runtime =
            setup_authorization(&config, infra.db_write.clone(), &principal_policy)?;

        let (project_lifecycle, lifecycle_repo, private_routes) = setup_project_lifecycle(
            &config,
            infra.db_write.clone(),
            principal_policy.clone(),
            directory.clone(),
            infra.peers.custody.clone(),
            authz_runtime.wake.clone(),
            authz_runtime.private_routes,
        );
        let outbox_dispatcher = Arc::new(OutboxDispatcher::new(
            infra.db.clone(),
            event_publisher.clone(),
            OutboxConfig::default(),
        ));
        let (
            project_usecase,
            component_usecase,
            member_usecase,
            apparatus_event_consumer,
            consumer_status,
            binding_grant_snapshots,
            publications,
        ) = setup_application(
            &config,
            ApplicationSetupDeps {
                db: infra.db,
                event_publisher,
                access: project_access(&user_id_extractor, authz_runtime.checker.clone())?,
                peers: infra.peers,
                organization_budget: infra.organization_budget.clone(),
                wake: authz_runtime.wake.clone(),
                lifecycle_repo,
            },
        )
        .await?;

        let command_service = commands(
            &config,
            infra.db_write.clone(),
            project_usecase,
            component_usecase,
            member_usecase,
            project_lifecycle.clone(),
        );
        let state = AppState::new(
            command_service,
            user_id_extractor,
            project_checker(infra.db_write.clone(), directory, authz_runtime.checker),
        );
        let readiness = build_readiness(
            infra.db_write,
            publisher_status,
            publisher_transport,
            consumer_status,
            apparatus_event_consumer.as_ref(),
            &infra.apparatus_runtime,
        );
        tracing::info!("Manifesto application initialized successfully");
        Ok(Self {
            organization_budget: infra.organization_budget,
            config,
            state,
            apparatus_event_consumer,
            outbox_dispatcher,
            apparatus_runtime: infra.apparatus_runtime,
            readiness,
            project_lifecycle,
            grant_snapshot_extractor,
            binding_grant_snapshots,
            runtime_maintenance: infra.runtime_maintenance,
            publications: publications.map(crate::custody_delivery::Dispatcher::new),
            private_routes,
            wake_publisher: authz_runtime.wake,
            wake_subscriber: authz_runtime.subscriber,
            wake_shutdown: authz_runtime.shutdown,
        })
    }

    /// Authoritative project-lifecycle capability for monolith IAM and Hive bridges (ADR 0425).
    #[must_use]
    pub fn project_lifecycle(&self) -> Arc<ProjectLifecycleUseCase> {
        self.project_lifecycle.clone()
    }

    fn spawn_http(
        &self,
        server_config: ServerConfig,
    ) -> Result<tokio::task::JoinHandle<Result<(), Error>>, Error> {
        let state = self.state.clone();
        let probe = self.readiness.clone();
        let grant_snapshot_auth = self.grant_snapshot_extractor.clone();
        let budget = self.organization_budget.clone();
        let private_routes = self.private_routes.clone();
        let runtime_origin_auth =
            crate::runtime_service_origin::build_runtime_service_origin(&server_config)?;
        Ok(tokio::spawn(async move {
            create_app_routes_with_private(
                state,
                grant_snapshot_auth,
                runtime_origin_auth,
                server_config,
                probe,
                budget,
                private_routes,
            )
            .await
            .map_err(|e| anyhow::anyhow!("HTTP server failed: {e}"))
        }))
    }

    /// Start the HTTP server
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP server or a background task fails.
    pub async fn run(self, server_config: ServerConfig) -> Result<(), Error> {
        let mut server_handle = self.spawn_http(server_config)?;

        let background_tasks = self.start_background_tasks();
        if !background_tasks.is_empty() {
            let mut background_handle = spawn_background_supervisor(background_tasks);
            tracing::info!("Starting Manifesto HTTP server and background tasks");

            let mut background_selected = false;
            let mut server_selected = false;
            let shutdown_result: Result<(), Error> = tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("Shutdown signal received; stopping Manifesto runtime");
                    Ok(())
                }
                result = &mut background_handle => {
                    background_selected = true;
                    match result {
                        Ok(Ok(())) => {
                            tracing::info!("Manifesto background tasks completed");
                            Ok(())
                        }
                        Ok(Err(error)) => Err(error),
                        Err(error) => Err(anyhow::anyhow!("Manifesto background supervisor task panicked: {error}")),
                    }
                }
                result = &mut server_handle => {
                    server_selected = true;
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

            self.stop_background_tasks().await;
            drain_unselected_task(background_handle, background_selected).await;
            drain_unselected_task(server_handle, server_selected).await;

            return shutdown_result;
        }

        tracing::info!("Starting Manifesto HTTP server without apparatus queue consumer");

        let mut server_selected = false;
        let shutdown_result: Result<(), Error> = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Shutdown signal received; stopping Manifesto HTTP server");
                Ok(())
            }
            result = &mut server_handle => {
                server_selected = true;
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

        drain_unselected_task(server_handle, server_selected).await;

        shutdown_result
    }

    pub fn router(&self) -> Router {
        attach_ready(
            create_router(
                self.state.clone(),
                self.grant_snapshot_extractor.clone(),
                Arc::new(manifesto_http_server::RejectRuntimeServiceOrigin),
            )
            .layer(axum::Extension(self.organization_budget.clone())),
            self.readiness.clone(),
        )
    }

    /// Build the unprefixed Manifesto router with `PeerSanGuard` wired on the
    /// internal grant-snapshot endpoint whenever `server` enables TLS + client CA.
    ///
    /// # Errors
    ///
    /// Returns an error if `MANIFESTO_GRANT_SNAPSHOT_PEER_SAN` is invalid.
    pub fn router_for_server(&self, server: &ServerConfig) -> Result<Router, Error> {
        build_server_router(
            self.state.clone(),
            self.grant_snapshot_extractor.clone(),
            self.organization_budget.clone(),
            self.readiness.clone(),
            server,
        )
    }

    #[must_use]
    pub fn readiness(&self) -> Arc<ReadinessProbe> {
        self.readiness.clone()
    }

    /// Local setup runner only. This is not exposed by router()/HTTP/queue and
    /// still requires the separately verified maintenance channel for each act.
    #[must_use]
    pub const fn runtime_maintenance(
        &self,
    ) -> &crate::runtime_maintenance::RuntimeMaintenanceRunner {
        &self.runtime_maintenance
    }

    /// Binding-grant snapshot reader (ADR-0104 `InProcess` injection).
    ///
    /// Present after a successful [`Self::new`]. Callers in the monolith
    /// composition root must fail-closed if this returns [`None`].
    #[must_use]
    pub fn binding_grant_snapshots(
        &self,
    ) -> Option<Arc<dyn manifesto_application::BindingGrantSnapshotReader>> {
        self.binding_grant_snapshots.clone()
    }

    #[must_use]
    pub fn start_background_tasks(&self) -> Vec<tokio::task::JoinHandle<anyhow::Result<()>>> {
        let mut tasks = Vec::new();
        if let Some(dispatcher) = &self.publications {
            tasks.push(dispatcher.start());
        }

        if let Some(consumer) = self.apparatus_event_consumer.clone() {
            tasks.push(tokio::spawn(async move {
                consumer
                    .start()
                    .await
                    .map_err(|e| anyhow::anyhow!("Manifesto apparatus consumer failed: {e}"))
            }));
        }

        let dispatcher = self.outbox_dispatcher.clone();
        tasks.push(tokio::spawn(async move {
            dispatcher
                .start()
                .await
                .map_err(|e| anyhow::anyhow!("Manifesto outbox dispatcher failed: {e}"))
        }));

        if let Some(publisher) = self.wake_publisher.clone() {
            let shutdown = self.wake_shutdown.subscribe();
            tasks.push(tokio::spawn(async move {
                publisher.run_pump(shutdown).await;
                Ok(())
            }));
        }
        if let Some(subscriber) = self.wake_subscriber.clone() {
            let shutdown = self.wake_shutdown.subscribe();
            tasks.push(tokio::spawn(async move {
                subscriber.run(shutdown).await;
                Ok(())
            }));
        }

        tasks
    }

    pub async fn stop_background_tasks(&self) {
        let _ = self.wake_shutdown.send(true);
        if let Some(dispatcher) = &self.publications {
            dispatcher.stop();
        }
        self.apparatus_runtime.abort();
        if let Err(e) = self.outbox_dispatcher.stop().await {
            tracing::error!("Failed to stop Manifesto outbox dispatcher: {}", e);
        }

        if let Some(consumer) = self.apparatus_event_consumer.clone() {
            if let Err(e) = consumer.stop().await {
                tracing::error!("Failed to stop Manifesto apparatus consumer: {}", e);
            }
        }
    }
}

struct ManifestoInfraParts {
    peers: ManifestoOutboundOverrides,
    db: DbConnectionPool,
    db_write: Arc<sea_orm::DatabaseConnection>,
    organization_budget: SharedBudget,
    runtime_maintenance: crate::runtime_maintenance::RuntimeMaintenanceRunner,
    apparatus_runtime: ApparatusRuntimeHandle,
}

async fn prepare_manifesto_infra(
    config: &AppConfig,
    maintenance: crate::runtime_maintenance::RuntimeMaintenanceOverrides,
    overrides: ManifestoOutboundOverrides,
    client: BudgetClient,
) -> Result<ManifestoInfraParts, Error> {
    let peers = organization_clients(config, overrides).await?;
    let db = setup_database(config, peers.directory.is_some()).await?;
    let db_write = db.get_write_connection();
    let organization_budget = client.bind(db_write.clone());
    let (runtime_maintenance, apparatus_runtime) =
        setup_runtime_and_apparatus(config, db_write.clone(), maintenance).await?;
    Ok(ManifestoInfraParts {
        peers,
        db,
        db_write,
        organization_budget,
        runtime_maintenance,
        apparatus_runtime,
    })
}

fn build_readiness(
    db_write: Arc<sea_orm::DatabaseConnection>,
    publisher_status: ComponentStatus,
    publisher_transport: Option<Arc<rustycog::events::ConcreteEventPublisher>>,
    consumer_status: ComponentStatus,
    apparatus_event_consumer: Option<&Arc<ApparatusEventConsumer>>,
    apparatus_runtime: &ApparatusRuntimeHandle,
) -> Arc<ReadinessProbe> {
    Arc::new(
        ReadinessProbe::new("manifesto")
            .with_database(db_write)
            .with_publisher(publisher_status, publisher_transport)
            .with_consumer(
                consumer_status,
                apparatus_event_consumer.map(|consumer| consumer.inner()),
            )
            .with_liveness("apparatus_runtime", apparatus_runtime.live_flag()),
    )
}

fn setup_auth_extractors(config: &AppConfig) -> Result<AuthExtractors, Error> {
    let user_id_extractor = UserIdExtractor::new(platform_user_auth::resource_auth_config(
        config.auth.clone(),
    ))
    .map(platform_user_auth::retire_platform_user_bearer)
    .map_err(|e| anyhow::anyhow!("Invalid auth configuration: {e}"))?;
    let grant_snapshot_extractor = grant_snapshot_user_id_extractor(config)?;
    let principal_policy = user_id_extractor
        .principal_policy()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("PRINCIPAL_POLICY_UNAVAILABLE"))?;
    Ok((
        user_id_extractor,
        grant_snapshot_extractor,
        principal_policy,
    ))
}

fn spawn_background_supervisor(
    background_tasks: Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
) -> tokio::task::JoinHandle<Result<(), Error>> {
    tokio::spawn(async move {
        let mut join_set = tokio::task::JoinSet::new();
        for task in background_tasks {
            join_set.spawn(async move {
                task.await.map_err(|error| {
                    anyhow::anyhow!("Manifesto background task panicked: {error}")
                })?
            });
        }
        while let Some(result) = join_set.join_next().await {
            result.map_err(|error| {
                anyhow::anyhow!("Manifesto background task monitor panicked: {error}")
            })??;
        }
        Ok(())
    })
}
fn project_access(
    extractor: &UserIdExtractor,
    checker: Arc<dyn PermissionChecker>,
) -> Result<ProjectAccess, Error> {
    let policy = extractor
        .principal_policy()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("PRINCIPAL_POLICY_UNAVAILABLE"))?;
    Ok(ProjectAccess { checker, policy })
}

fn project_checker(
    db: Arc<sea_orm::DatabaseConnection>,
    directory: Option<Arc<dyn OrganizationDirectory>>,
    independent: Arc<dyn PermissionChecker>,
) -> Arc<dyn PermissionChecker> {
    match directory {
        Some(directory) => Arc::new(manifesto_infra::directory::ProjectDirectoryChecker {
            db,
            directory,
            independent,
        }),
        None => independent,
    }
}

async fn setup_publisher(
    config: &AppConfig,
    publisher: Option<Arc<dyn EventPublisher<DomainError>>>,
) -> Result<EventPublisherSetup, Error> {
    if let Some(publisher) = publisher {
        signal_queue_status(
            "manifesto",
            QueueRole::Publisher,
            &ComponentStatus::Injected,
        );
        return Ok((publisher, ComponentStatus::Injected, None));
    }
    let signaled = create_signaled_multi_queue_event_publisher(
        "manifesto",
        &config.queue,
        None,
        Arc::new(ManifestoErrorMapper),
    )
    .await?;
    Ok((
        signaled.publisher,
        signaled.status,
        Some(signaled.transport),
    ))
}

fn commands(
    config: &AppConfig,
    db: Arc<sea_orm::DatabaseConnection>,
    project: Arc<dyn manifesto_application::ProjectUseCase>,
    component: Arc<dyn manifesto_application::ComponentUseCase>,
    member: Arc<dyn manifesto_application::MemberUseCase>,
    project_lifecycle: Arc<ProjectLifecycleUseCase>,
) -> Arc<GenericCommandService> {
    let runtime_control =
        Arc::new(manifesto_infra::apparatus_runtime::runtime_control::SqlRuntimeControl::new(db));
    let registry = ManifestoCommandRegistryFactory::create_manifesto_registry_full(
        project,
        component,
        member,
        &config.command,
        Some(runtime_control),
        Some(project_lifecycle),
    );
    Arc::new(GenericCommandService::new(Arc::new(registry)))
}

async fn organization_clients(
    config: &AppConfig,
    overrides: ManifestoOutboundOverrides,
) -> Result<ManifestoOutboundOverrides, Error> {
    if overrides.directory.is_some()
        || (config.local_organizations_only
            && config.directory_access.is_none()
            && overrides.custody.is_some())
    {
        return Ok(overrides);
    }
    if overrides.custody.is_some() {
        anyhow::bail!("A managed custody override requires an organization directory");
    }
    let settings = match (
        config.local_organizations_only,
        config.directory_access.clone(),
    ) {
        (true, None) => return Ok(ManifestoOutboundOverrides::default()),
        (false, Some(settings)) => settings,
        (false, None) => {
            anyhow::bail!("Manifesto requires directory_access for managed organizations")
        }
        (true, Some(_)) => {
            anyhow::bail!("local_organizations_only conflicts with directory_access")
        }
    };
    tokio::task::spawn_blocking(move || {
        let directory = manifesto_infra::directory::HttpOrganizationDirectory::new(
            &settings.origin,
            &settings.ca_file,
            &settings.identity_file,
            &settings.token_file,
        )?;
        let custody = settings
            .custody_token_file
            .as_deref()
            .map(|path| directory.custody(path))
            .transpose()?
            .map(|client| Arc::new(client) as Arc<dyn ProjectCustody>);
        Ok(ManifestoOutboundOverrides {
            directory: Some(Arc::new(directory)),
            custody,
        })
    })
    .await?
}

#[cfg(test)]
mod directory_tests {
    use super::*;

    #[tokio::test]
    async fn standalone_directory_is_required_unless_local_only_is_explicit() {
        let mut config = AppConfig::default();
        assert!(
            organization_clients(&config, ManifestoOutboundOverrides::default())
                .await
                .is_err()
        );
        config.local_organizations_only = true;
        assert!(matches!(
            organization_clients(&config, ManifestoOutboundOverrides::default()).await,
            Ok(ManifestoOutboundOverrides {
                directory: None,
                custody: None
            })
        ));
        config.directory_access = Some(manifesto_configuration::DirectoryAccessConfig {
            origin: "http://invalid.example".into(),
            ca_file: String::new(),
            identity_file: String::new(),
            token_file: String::new(),
            custody_token_file: None,
        });
        assert!(
            organization_clients(&config, ManifestoOutboundOverrides::default())
                .await
                .is_err()
        );
        config.local_organizations_only = false;
        assert!(
            organization_clients(&config, ManifestoOutboundOverrides::default())
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
mod setup_authorization_tests {
    use super::{setup_authorization, AppConfig};
    use manifesto_configuration::{
        AuthorizationJournalConfig, HiveAuthorizationReaderConfig, WakeRedisConfig,
    };
    use rustycog::permission::PrincipalPolicy;
    use std::sync::Arc;

    fn test_config() -> AppConfig {
        let mut config = AppConfig::default();
        config.openfga.store_id = "store-test".into();
        config.openfga.authorization_model_id = Some("model-test".into());
        config.openfga.cache_ttl_seconds = Some(15);
        config
    }

    fn write_tls_material(dir: &std::path::Path) -> (String, String, String) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["manifesto-authz".into()])
            .unwrap()
            .signed_by(&leaf_key, &ca, &ca_key)
            .unwrap();
        let ca_path = dir.join("ca.pem");
        let id_path = dir.join("id.pem");
        let pw_path = dir.join("wake.pw");
        std::fs::write(&ca_path, ca.pem()).unwrap();
        std::fs::write(
            &id_path,
            format!("{}{}", leaf.pem(), leaf_key.serialize_pem()),
        )
        .unwrap();
        std::fs::write(&pw_path, "secret-pass\n").unwrap();
        (
            ca_path.to_string_lossy().into_owned(),
            id_path.to_string_lossy().into_owned(),
            pw_path.to_string_lossy().into_owned(),
        )
    }

    #[test]
    fn setup_authorization_covers_disabled_local_fenced_and_invalid_configs() {
        let mut config = test_config();
        let db = Arc::new(sea_orm::DatabaseConnection::default());
        let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();

        let off = setup_authorization(&config, db.clone(), &policy).unwrap();
        assert!(off.private_routes.is_none());
        assert!(off.wake.is_none());
        assert!(off.subscriber.is_none());

        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "envoy-mesh".into(),
            hive_reader: None,
            wake: None,
        });
        assert!(setup_authorization(&config, db.clone(), &policy).is_err());

        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "sentinel-projection".into(),
            hive_reader: None,
            wake: None,
        });
        let local = setup_authorization(&config, db.clone(), &policy).unwrap();
        assert!(local.private_routes.is_some());
        assert!(local.wake.is_some());
        assert!(local.subscriber.is_none());

        let dir = tempfile::tempdir().unwrap();
        let (ca_file, identity_file, password_file) = write_tls_material(dir.path());
        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "sentinel-projection".into(),
            hive_reader: Some(HiveAuthorizationReaderConfig {
                origin: "https://hive:8443".into(),
                ca_file: ca_file.clone(),
                identity_file: identity_file.clone(),
            }),
            wake: Some(WakeRedisConfig {
                redis_url: "rediss://127.0.0.1:6379".into(),
                username: "authz-manifesto".into(),
                password_file,
                ca_file: ca_file.clone(),
                channel: "authz:v1:wake:manifesto".into(),
                hive_channel: Some("authz:v1:wake:hive".into()),
            }),
        });
        let live = setup_authorization(&config, db.clone(), &policy).unwrap();
        assert!(live.private_routes.is_some());
        assert!(live.wake.is_some());
        assert!(live.subscriber.is_some());

        config.authorization.as_mut().unwrap().hive_reader = Some(HiveAuthorizationReaderConfig {
            origin: "http://hive:8443".into(),
            ca_file,
            identity_file,
        });
        assert!(setup_authorization(&config, db, &policy).is_err());
    }
}

struct ManifestoAuthorizationRuntime {
    checker: Arc<dyn PermissionChecker>,
    private_routes: Option<Router>,
    wake: Option<authorization_journal::wake::WakePublisher>,
    subscriber: Option<Arc<authorization_journal::wake::WakeSubscriber>>,
    shutdown: tokio::sync::watch::Sender<bool>,
}

fn to_wake_config(
    cfg: &manifesto_configuration::WakeRedisConfig,
) -> authorization_journal::wake::WakeConfig {
    authorization_journal::wake::WakeConfig {
        redis_url: cfg.redis_url.clone(),
        username: cfg.username.clone(),
        password_file: cfg.password_file.clone(),
        ca_file: cfg.ca_file.clone(),
        channel: cfg.channel.clone(),
    }
}

fn setup_authorization(
    config: &AppConfig,
    db_write: Arc<sea_orm::DatabaseConnection>,
    principal_policy: &rustycog::permission::PrincipalPolicy,
) -> Result<ManifestoAuthorizationRuntime, Error> {
    use authorization_journal::{
        private::{manifesto_routes, reader_client, DnsSanPeerVerifier, Endpoint},
        wake::{NotifyingProjection, WakePublisher},
        writer, Binding, Writer,
    };

    let (shutdown, _) = tokio::sync::watch::channel(false);
    let Some(authz) = &config.authorization else {
        return Ok(ManifestoAuthorizationRuntime {
            checker: setup_permission_checker(config)?,
            private_routes: None,
            wake: None,
            subscriber: None,
            shutdown,
        });
    };
    let binding = Binding {
        store_id: config.openfga.store_id.clone(),
        model_id: config.openfga.authorization_model_id.clone(),
        principal: principal_policy.clone(),
    };
    let wake_cfg = authz.wake.as_ref().map(to_wake_config);
    let wake = match &wake_cfg {
        Some(cfg) => WakePublisher::connect(cfg)
            .map_err(|_| Error::msg("Invalid Manifesto authorization wake Redis configuration"))?,
        None => WakePublisher::local_only(),
    };
    let projection = Arc::new(NotifyingProjection::new(
        writer::projection(db_write.clone(), Writer::Manifesto),
        wake.clone(),
    ));
    let verifier = Arc::new(
        DnsSanPeerVerifier::for_auth_config(authz.sentinel_san.clone(), None, &config.auth)
            .map_err(|_| Error::msg("Invalid Manifesto authorization peer SAN configuration"))?,
    );
    let routes = manifesto_routes(binding.clone(), verifier, projection)
        .map_err(|_| Error::msg("Invalid Manifesto private authorization routes"))?;
    let hive_reader = match &authz.hive_reader {
        Some(reader) => Some(
            reader_client(
                &Endpoint {
                    origin: reader.origin.clone(),
                    ca_file: reader.ca_file.clone(),
                    identity_file: reader.identity_file.clone(),
                },
                binding,
            )
            .map_err(|_| Error::msg("Invalid Hive authorization reader configuration"))?,
        ),
        None => None,
    };
    let (checker, subscriber) = build_fenced_checker(
        config,
        db_write,
        principal_policy,
        wake_cfg.as_ref(),
        authz.wake.as_ref().and_then(|w| w.hive_channel.as_deref()),
        &wake,
        hive_reader,
    )?;
    Ok(ManifestoAuthorizationRuntime {
        checker,
        private_routes: Some(routes),
        wake: Some(wake),
        subscriber,
        shutdown,
    })
}

type FencedChecker = (
    Arc<dyn PermissionChecker>,
    Option<Arc<authorization_journal::wake::WakeSubscriber>>,
);

fn build_fenced_checker(
    config: &AppConfig,
    db_write: Arc<sea_orm::DatabaseConnection>,
    principal_policy: &rustycog::permission::PrincipalPolicy,
    wake_cfg: Option<&authorization_journal::wake::WakeConfig>,
    hive_channel: Option<&str>,
    wake: &authorization_journal::wake::WakePublisher,
    hive_reader: Option<authorization_journal::private::ReaderClient>,
) -> Result<FencedChecker, Error> {
    use authorization_journal::{
        wake::{FeedSource, WakeSubscriber},
        writer, Writer,
    };

    let Some(cfg) = wake_cfg else {
        return Ok((setup_permission_checker(config)?, None));
    };
    let raw_checker: Arc<dyn PermissionChecker> = Arc::new(
        OpenFgaPermissionChecker::new(config.openfga.clone())
            .map_err(|e| anyhow::anyhow!("Invalid OpenFGA configuration: {e}"))?,
    );
    let hierarchy = Arc::new(manifesto_infra::authorization::ProjectHierarchyCache::new());
    let (hive_feed, hive_proof) = match hive_reader {
        Some((f, p)) => (Some(f), Some(p)),
        None => (None, None),
    };
    let authority = Arc::new(
        manifesto_infra::authorization::ManifestoAuthorizationAuthority::new(
            db_write.clone(),
            principal_policy.clone(),
            hierarchy.clone(),
            hive_proof,
        ),
    );
    let ttl = Duration::from_secs(config.openfga.cache_ttl_seconds.unwrap_or(15));
    let (scoped, invalidator) =
        CachedPermissionChecker::with_invalidation(raw_checker, ttl, 10_000, authority);
    let mut sources = vec![FeedSource {
        writer: Writer::Manifesto,
        feed: writer::feed(db_write.clone(), Writer::Manifesto),
        channel: cfg.channel.clone(),
        local_wake: Some(wake.local_notifier()),
    }];
    if let (Some(feed), Some(channel)) = (hive_feed, hive_channel) {
        sources.push(FeedSource {
            writer: Writer::Hive,
            feed,
            channel: channel.to_owned(),
            local_wake: None,
        });
    }
    let sub = WakeSubscriber::new(cfg, sources, principal_policy.clone(), invalidator)
        .map_err(|_| Error::msg("Invalid Manifesto authorization wake subscriber"))?;
    let aware = Arc::new(manifesto_infra::authorization::HierarchyAwareChecker {
        db: db_write,
        hierarchy,
        inner: sub.wrap_checker(Arc::new(scoped)),
    });
    Ok((
        Arc::new(MetricsPermissionChecker::new(aware)),
        Some(Arc::new(sub)),
    ))
}

fn setup_permission_checker(config: &AppConfig) -> Result<Arc<dyn PermissionChecker>, Error> {
    let raw_checker: Arc<dyn PermissionChecker> = Arc::new(
        OpenFgaPermissionChecker::new(config.openfga.clone())
            .map_err(|e| anyhow::anyhow!("Invalid OpenFGA configuration: {e}"))?,
    );
    let cache_ttl_seconds = config.openfga.cache_ttl_seconds.unwrap_or(15);
    let metered_inner: Arc<dyn PermissionChecker> = if cache_ttl_seconds == 0 {
        raw_checker
    } else {
        Arc::new(CachedPermissionChecker::new(
            raw_checker,
            Duration::from_secs(cache_ttl_seconds),
            10_000,
        ))
    };
    Ok(Arc::new(MetricsPermissionChecker::new(metered_inner)))
}

/// A selected task has already returned its output; do not await it again.
async fn drain_unselected_task<T>(handle: tokio::task::JoinHandle<T>, selected: bool) {
    if !selected {
        handle.abort();
        let _ = handle.await;
    }
}

/// Build the dedicated snapshot GET extractor from `[apparatus.grant_snapshot_auth]`.
///
/// # Errors
///
/// Returns an opaque error if the dedicated key, issuer/audience or explicit
/// service principal policy is missing or invalid (fail closed).
fn grant_snapshot_user_id_extractor(config: &AppConfig) -> Result<Arc<UserIdExtractor>, Error> {
    let auth = &config.apparatus.grant_snapshot_auth;
    auth.validate()?;
    let extractor = UserIdExtractor::new(AuthConfig {
        jwt: JwtAuthConfig {
            hs256_secret: auth.hs256_secret.clone(),
            issuer: Some(auth.issuer.clone()),
            audience: Some(auth.audience.clone()),
            // This policy is local to the service GET, not the IAM account routes.
            platform_issuer: auth.service_principal_issuer.clone(),
            allow_historical_platform_issuer: Some(false),
            allowed_algorithms: vec!["HS256".to_owned()],
            ..JwtAuthConfig::default()
        },
        ..AuthConfig::default()
    })
    .map_err(|_| anyhow::anyhow!("Invalid grant snapshot auth configuration"))?;
    Ok(Arc::new(extractor))
}

#[cfg(test)]
#[path = "../../tests/fixtures/grant_snapshot_service_policy.rs"]
mod grant_snapshot_service_policy_tests;

#[cfg(test)]
#[path = "../../tests/fixtures/runtime_supervision.rs"]
mod runtime_supervision_tests;

/// Setup database connection
async fn setup_database(config: &AppConfig, uses_hive: bool) -> Result<DbConnectionPool, Error> {
    tracing::info!("Connecting to database");

    let db_pool = DbConnectionPool::new(&config.database).await?;
    let read_conn =
        (!config.database.read_replicas.is_empty()).then(|| db_pool.get_read_connection());
    tenant_vault::enforce_process_postgres_role(
        "manifesto",
        db_pool.get_write_connection().as_ref(),
        read_conn.as_deref(),
    )
    .await?;
    manifesto_infra::directory::bind_directory_mode(&db_pool.get_write_connection(), uses_hive)
        .await?;
    tracing::info!(
        "Database connection pool initialized with {} read replicas",
        if config.database.read_replicas.is_empty() {
            0
        } else {
            config.database.read_replicas.len()
        }
    );
    tracing::info!("Database connection established");
    Ok(db_pool)
}

async fn setup_runtime_and_apparatus(
    config: &AppConfig,
    db_write: Arc<sea_orm::DatabaseConnection>,
    maintenance: crate::runtime_maintenance::RuntimeMaintenanceOverrides,
) -> Result<
    (
        crate::runtime_maintenance::RuntimeMaintenanceRunner,
        ApparatusRuntimeHandle,
    ),
    Error,
> {
    let runtime_maintenance = crate::runtime_maintenance::RuntimeMaintenanceRunner::new(
        crate::runtime_maintenance::compose(db_write.clone(), config, maintenance).await?,
    );
    let tick_interval = manifesto_infra::apparatus_runtime::APPARATUS_TICK_INTERVAL;
    let apparatus_runtime = start_apparatus_runtime(
        db_write,
        Arc::new(InProcessApparatusRuntime::new()),
        format!("manifesto-{}", std::process::id()),
        tick_interval,
    );
    Ok((runtime_maintenance, apparatus_runtime))
}

fn setup_project_lifecycle(
    config: &AppConfig,
    db_write: Arc<sea_orm::DatabaseConnection>,
    principal_policy: Arc<rustycog::permission::PrincipalPolicy>,
    directory: Option<Arc<dyn OrganizationDirectory>>,
    custody: Option<Arc<dyn ProjectCustody>>,
    wake: Option<authorization_journal::wake::WakePublisher>,
    mut private_routes: Option<Router>,
) -> (
    Arc<ProjectLifecycleUseCase>,
    Arc<dyn manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository>,
    Option<Router>,
) {
    let lifecycle_repo = Arc::new(
        manifesto_infra::repository::account_lifecycle::PostgresProjectLifecycleRepository::new(
            db_write, wake,
        ),
    );
    let project_lifecycle = Arc::new(ProjectLifecycleUseCase::new(
        lifecycle_repo.clone(),
        principal_policy,
        directory,
        custody,
    ));
    if !config.account_lifecycle.allowed_peer_sans.is_empty() {
        let lifecycle_routes =
            manifesto_http_server::handlers::account_lifecycle::internal_account_lifecycle_routes(
                project_lifecycle.clone(),
                &config.account_lifecycle.allowed_peer_sans,
            );
        private_routes = Some(match private_routes {
            Some(existing) => existing.merge(lifecycle_routes),
            None => lifecycle_routes,
        });
    }
    (project_lifecycle, lifecycle_repo, private_routes)
}

struct ApplicationSetupDeps {
    db: DbConnectionPool,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    access: ProjectAccess,
    peers: ManifestoOutboundOverrides,
    organization_budget: SharedBudget,
    wake: Option<authorization_journal::wake::WakePublisher>,
    lifecycle_repo:
        Arc<dyn manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository>,
}

/// Setup use cases with their dependencies
async fn setup_application(
    config: &AppConfig,
    deps: ApplicationSetupDeps,
) -> Result<ApplicationUseCases, Error> {
    let ApplicationSetupDeps {
        db,
        event_publisher,
        access,
        peers,
        organization_budget,
        wake,
        lifecycle_repo,
    } = deps;
    let ManifestoOutboundOverrides { directory, custody } = peers;
    let publications = custody.map(|peer| {
        let queue = manifesto_infra::repository::project_publication::ProjectPublicationWriter(
            db.get_write_connection(),
        );
        manifesto_application::ProjectPublications::new(Arc::new(queue), peer)
    });
    let (project_service, component_service, member_service, permission_service) =
        setup_domain(&db, config)?;
    let apparatus_binding_source = Arc::new(SqlApparatusBindingSourceLookup::new(
        db.get_read_connection(),
    ));
    let binding_grant_reader: Arc<dyn manifesto_application::BindingGrantSnapshotReader> =
        Arc::new(SqlBindingGrantSnapshotReader::new(db.get_read_connection()));
    let binding_consent_writer = Arc::new(SqlBindingConsentWriter::new(db.get_write_connection()));
    let project_authorization_uow = Arc::new(
        ProjectAuthorizationUnitOfWorkImpl::new(db, OutboxRecorder::new()).with_wake(wake),
    );
    let org_scope = Arc::new(OpenFgaOrgScopeLookup::new(
        OpenFgaPermissionChecker::new(config.openfga.clone())
            .map_err(|e| anyhow::anyhow!("Invalid OpenFGA configuration for org scope: {e}"))?,
    ));

    let org_permission_checker = access.checker.clone();
    let project_usecase = Arc::new(
        ProjectUseCaseImpl::new(
            project_service.clone(),
            component_service.clone(),
            member_service.clone(),
            permission_service.clone(),
            event_publisher.clone(),
            config.service.business.clone(),
            access,
        )
        .with_project_authorization_uow(project_authorization_uow.clone())
        .with_organization_budget(organization_budget.clone())
        .with_directory(directory.clone())
        .with_publications(publications.clone())
        .with_org_scope(org_scope)
        .with_lifecycle_repo(lifecycle_repo),
    );

    let component_usecase = Arc::new(
        ComponentUseCaseImpl::new(
            component_service.clone(),
            project_service.clone(),
            member_service.clone(),
            permission_service.clone(),
            event_publisher.clone(),
            config.service.business.clone(),
            org_permission_checker,
        )
        .with_authorization_uow(project_authorization_uow.clone())
        .with_binding_grant_reader(binding_grant_reader.clone())
        .with_binding_consent_writer(binding_consent_writer),
    );

    let member_usecase = Arc::new(
        MemberUseCaseImpl::new(
            member_service.clone(),
            project_service.clone(),
            permission_service.clone(),
            event_publisher.clone(),
            config.service.business.clone(),
        )
        .with_directory(directory)
        .with_organization_budget(organization_budget)
        .with_authorization_uow(project_authorization_uow),
    );

    let (apparatus_event_consumer, consumer_status) =
        setup_consumer(config, component_service, apparatus_binding_source).await?;

    Ok((
        project_usecase,
        component_usecase,
        member_usecase,
        apparatus_event_consumer,
        consumer_status,
        Some(binding_grant_reader),
        publications,
    ))
}

async fn setup_consumer(
    config: &AppConfig,
    components: Arc<dyn manifesto_domain::service::ComponentService>,
    bindings: Arc<SqlApparatusBindingSourceLookup>,
) -> Result<(Option<Arc<ApparatusEventConsumer>>, ComponentStatus), Error> {
    let processor = Arc::new(ComponentStatusProcessor::new(components, bindings));
    let consumer = ApparatusEventConsumer::new(&config.queue, processor)
        .await
        .map_err(|error| anyhow::anyhow!("Failed to create apparatus event consumer: {error}"))?;
    let status = consumer.transport_status().clone();
    if consumer.is_noop() {
        tracing::info!("Manifesto will run without a background apparatus queue consumer");
        Ok((None, status))
    } else {
        Ok((Some(Arc::new(consumer)), status))
    }
}

fn setup_domain(db: &DbConnectionPool, config: &AppConfig) -> Result<DomainServices, Error> {
    let (
        project_repo,
        component_repo,
        member_repo,
        permission_repo,
        resource_repo,
        role_permission_repo,
        member_role_permission_repo,
    ) = setup_repositories(db);

    let component_service_adapter = Arc::new(ComponentServiceClient::new(
        config.service.component_service.base_url.clone(),
        config.service.component_service.api_key.clone(),
        config.service.component_service.timeout_seconds,
    )?);

    let permission_service: Arc<dyn manifesto_domain::service::PermissionService> =
        Arc::new(manifesto_domain::service::PermissionServiceImpl::new(
            permission_repo,
            resource_repo,
            role_permission_repo,
            member_role_permission_repo,
        ));

    let project_service = Arc::new(ProjectServiceImpl::new(
        project_repo,
        component_repo.clone(),
    ));

    let component_service = Arc::new(ComponentServiceImpl::new(
        component_repo,
        component_service_adapter,
        permission_service.clone(),
    ));

    let member_service = Arc::new(MemberServiceImpl::new(member_repo));

    Ok((
        project_service,
        component_service,
        member_service,
        permission_service,
    ))
}

fn setup_repositories(db: &DbConnectionPool) -> RepositoryBundle {
    // Read custody references, project ownership and direct grants on the writer.
    let project_read_repo = Arc::new(ProjectReadRepositoryImpl::new(db.get_write_connection()));
    let project_write_repo = Arc::new(ProjectWriteRepositoryImpl::new(db.get_write_connection()));
    let project_repo = Arc::new(ProjectRepositoryImpl::new(
        project_read_repo,
        project_write_repo,
    ));

    let component_read_repo = Arc::new(ComponentReadRepositoryImpl::new(db.get_read_connection()));
    let component_write_repo =
        Arc::new(ComponentWriteRepositoryImpl::new(db.get_write_connection()));
    let component_repo = Arc::new(ComponentRepositoryImpl::new(
        component_read_repo,
        component_write_repo,
    ));

    let permission_repo = Arc::new(PermissionReadRepositoryImpl::new(db.get_read_connection()));

    let resource_read_repo = Arc::new(ResourceReadRepositoryImpl::new(db.get_read_connection()));
    let resource_write_repo = Arc::new(ResourceWriteRepositoryImpl::new(db.get_write_connection()));
    let resource_repo = Arc::new(ResourceRepositoryImpl::new(
        resource_read_repo,
        resource_write_repo,
    ));

    let role_permission_read_repo = Arc::new(RolePermissionReadRepositoryImpl::new(
        db.get_write_connection(),
    ));
    let role_permission_write_repo = Arc::new(RolePermissionWriteRepositoryImpl::new(
        db.get_write_connection(),
    ));
    let role_permission_repo = Arc::new(RolePermissionRepositoryImpl::new(
        role_permission_read_repo.clone(),
        role_permission_write_repo,
    ));

    let pmrp_read_repo = Arc::new(ProjectMemberRolePermissionReadRepositoryImpl::new(
        db.get_write_connection(),
        role_permission_read_repo.clone(),
    ));
    let pmrp_write_repo = Arc::new(ProjectMemberRolePermissionWriteRepositoryImpl::new(
        db.get_write_connection(),
        role_permission_read_repo,
    ));
    let pmrp_repo = Arc::new(ProjectMemberRolePermissionRepositoryImpl::new(
        pmrp_read_repo.clone(),
        pmrp_write_repo,
    ));

    let member_read_repo = Arc::new(MemberReadRepositoryImpl::new(
        db.get_write_connection(),
        pmrp_read_repo.clone(),
    ));
    let member_write_repo = Arc::new(MemberWriteRepositoryImpl::new(
        db.get_write_connection(),
        pmrp_read_repo,
    ));
    let member_repo = Arc::new(MemberRepositoryImpl::new(
        member_read_repo,
        member_write_repo,
    ));

    (
        project_repo,
        component_repo,
        member_repo,
        permission_repo,
        resource_repo,
        role_permission_repo,
        pmrp_repo,
    )
}

fn build_server_router(
    state: AppState,
    grant_snapshot_extractor: Arc<UserIdExtractor>,
    organization_budget: manifesto_application::organization_budget::SharedBudget,
    readiness: Arc<ReadinessProbe>,
    server: &ServerConfig,
) -> Result<Router, Error> {
    let peer_sans = manifesto_http_server::grant_snapshot_peer_sans(server)?;
    Ok(attach_ready(
        manifesto_http_server::create_router_with_snapshot_peers(
            state,
            grant_snapshot_extractor,
            Arc::new(manifesto_http_server::RejectRuntimeServiceOrigin),
            peer_sans.as_deref(),
        )
        .layer(axum::Extension(organization_budget)),
        readiness,
    ))
}

#[cfg(test)]
mod server_router_tests {
    use super::build_server_router;
    use manifesto_application::organization_budget::{
        Operation, OrganizationBudget, Refusal, Scope, SharedBudget,
    };
    use readiness::ReadinessProbe;
    use rustycog::command::{CommandRegistry, GenericCommandService};
    use rustycog::config::{AuthConfig, JwtAuthConfig, ServerConfig};
    use rustycog::http::{AppState, UserIdExtractor};
    use rustycog::permission::InMemoryPermissionChecker;
    use std::sync::Arc;
    use uuid::Uuid;

    struct NoopBudget;
    impl OrganizationBudget for NoopBudget {
        fn charge<'life0, 'async_trait>(
            &'life0 self,
            _scope: Scope,
            _operation: Operation,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<(), Refusal>> + Send + 'async_trait>,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn build_server_router_succeeds_for_plain_and_tls_client_ca_servers() {
        let extractor = UserIdExtractor::new(AuthConfig {
            jwt: JwtAuthConfig {
                hs256_secret: Some("0123456789abcdef0123456789abcdef".to_owned()),
                platform_issuer: Some("https://iam.test".to_owned()),
                allow_historical_platform_issuer: Some(false),
                allowed_algorithms: vec!["HS256".to_owned()],
                ..JwtAuthConfig::default()
            },
            ..AuthConfig::default()
        })
        .expect("extractor");
        let snapshot_extractor = Arc::new(
            UserIdExtractor::new(AuthConfig {
                jwt: JwtAuthConfig {
                    hs256_secret: Some("0123456789abcdef0123456789abcdef".to_owned()),
                    platform_issuer: Some("https://iam.test".to_owned()),
                    allow_historical_platform_issuer: Some(false),
                    allowed_algorithms: vec!["HS256".to_owned()],
                    ..JwtAuthConfig::default()
                },
                ..AuthConfig::default()
            })
            .expect("snapshot extractor"),
        );
        let state = AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            extractor,
            Arc::new(InMemoryPermissionChecker::new()),
        );
        let budget: SharedBudget = Arc::new(NoopBudget);
        assert!(budget
            .charge(Scope::Organization(Uuid::new_v4()), Operation::Read)
            .await
            .is_ok());
        let probe = Arc::new(ReadinessProbe::new("manifesto-router-test"));

        assert!(build_server_router(
            state.clone(),
            snapshot_extractor.clone(),
            budget.clone(),
            probe.clone(),
            &ServerConfig::default(),
        )
        .is_ok());
        let tls_server = ServerConfig {
            tls_enabled: true,
            tls_client_ca_path: "/certs/ca.crt".into(),
            ..ServerConfig::default()
        };
        assert!(build_server_router(state, snapshot_extractor, budget, probe, &tls_server).is_ok());
    }
}
