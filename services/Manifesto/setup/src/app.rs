pub use manifesto_domain::{
    DirectoryVerdict, MaterialPart, MaterialPurpose, OrganizationDirectory, ProjectCustody,
    ProjectScope, PROJECT_CUSTODY_TIMEOUT,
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
use manifesto_http_server::{create_app_routes, create_router};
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

type HttpAuthority = (
    UserIdExtractor,
    Arc<UserIdExtractor>,
    Arc<dyn PermissionChecker>,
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
    /// Dedicated HS256 extractor for the binding grant snapshot GET.
    pub grant_snapshot_extractor: Arc<UserIdExtractor>,
    binding_grant_snapshots: Option<Arc<dyn manifesto_application::BindingGrantSnapshotReader>>,
    runtime_maintenance: crate::runtime_maintenance::RuntimeMaintenanceRunner,
    publications: Option<crate::custody_delivery::Dispatcher>,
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
        let peers = organization_clients(&config, overrides).await?;
        let directory = peers.directory.clone();

        let db = setup_database(&config, directory.is_some()).await?;
        let db_write = db.get_write_connection();
        let organization_budget = client.bind(db_write.clone());
        // Refuse false-config/persistent-fence rollback BEFORE any legacy tick
        // or consumer is started, not after a background task has escaped.
        let runtime_maintenance = crate::runtime_maintenance::RuntimeMaintenanceRunner::new(
            crate::runtime_maintenance::compose(db_write.clone(), &config, maintenance).await?,
        );
        let tick_interval = manifesto_infra::apparatus_runtime::APPARATUS_TICK_INTERVAL;
        let apparatus_runtime = start_apparatus_runtime(
            db_write.clone(),
            Arc::new(InProcessApparatusRuntime::new()),
            format!("manifesto-{}", std::process::id()),
            tick_interval,
        );

        let (event_publisher, publisher_status, publisher_transport) =
            setup_publisher(&config, maybe_event_publisher).await?;

        let (user_id_extractor, grant_snapshot_extractor, permission_checker) =
            http_authority(&config)?;

        let outbox_dispatcher = Arc::new(OutboxDispatcher::new(
            db.clone(),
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
            db,
            &config,
            event_publisher,
            project_access(&user_id_extractor, permission_checker.clone())?,
            peers,
            organization_budget.clone(),
        )
        .await?;

        let command_service = commands(
            &config,
            db_write.clone(),
            project_usecase,
            component_usecase,
            member_usecase,
        );

        let checker = project_checker(db_write.clone(), directory, permission_checker);
        let state = AppState::new(command_service, user_id_extractor, checker);

        let readiness = Arc::new(
            ReadinessProbe::new("manifesto")
                .with_database(db_write)
                .with_publisher(publisher_status, publisher_transport)
                .with_consumer(
                    consumer_status,
                    apparatus_event_consumer
                        .as_ref()
                        .map(|consumer| consumer.inner()),
                )
                .with_liveness("apparatus_runtime", apparatus_runtime.live_flag()),
        );

        tracing::info!("Manifesto application initialized successfully");

        Ok(Self {
            organization_budget,
            config,
            state,
            apparatus_event_consumer,
            outbox_dispatcher,
            apparatus_runtime,
            readiness,
            grant_snapshot_extractor,
            binding_grant_snapshots,
            runtime_maintenance,
            publications: publications.map(crate::custody_delivery::Dispatcher::new),
        })
    }

    fn spawn_http(
        &self,
        server_config: ServerConfig,
    ) -> Result<tokio::task::JoinHandle<Result<(), Error>>, Error> {
        let state = self.state.clone();
        let probe = self.readiness.clone();
        let grant_snapshot_auth = self.grant_snapshot_extractor.clone();
        let budget = self.organization_budget.clone();
        let runtime_origin_auth =
            crate::runtime_service_origin::build_runtime_service_origin(&server_config)?;
        Ok(tokio::spawn(async move {
            create_app_routes(
                state,
                grant_snapshot_auth,
                runtime_origin_auth,
                server_config,
                probe,
                budget,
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
            let mut background_handle = tokio::spawn(async move {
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

                Ok::<(), Error>(())
            });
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

        tasks
    }

    pub async fn stop_background_tasks(&self) {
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

fn http_authority(config: &AppConfig) -> Result<HttpAuthority, Error> {
    let extractor = UserIdExtractor::new(platform_user_auth::resource_auth_config(
        config.auth.clone(),
    ))
    .map(platform_user_auth::retire_platform_user_bearer)
    .map_err(|e| anyhow::anyhow!("Invalid auth configuration: {e}"))?;
    Ok((
        extractor,
        grant_snapshot_user_id_extractor(config)?,
        setup_permission_checker(config)?,
    ))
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
) -> Arc<GenericCommandService> {
    let runtime_control =
        Arc::new(manifesto_infra::apparatus_runtime::runtime_control::SqlRuntimeControl::new(db));
    let registry = ManifestoCommandRegistryFactory::create_manifesto_registry_with_runtime(
        project,
        component,
        member,
        &config.command,
        Some(runtime_control),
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

/// Setup use cases with their dependencies
async fn setup_application(
    db: DbConnectionPool,
    config: &AppConfig,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    access: ProjectAccess,
    peers: ManifestoOutboundOverrides,
    organization_budget: SharedBudget,
) -> Result<ApplicationUseCases, Error> {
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
    let project_authorization_uow = Arc::new(ProjectAuthorizationUnitOfWorkImpl::new(
        db,
        OutboxRecorder::new(),
    ));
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
        .with_org_scope(org_scope),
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
