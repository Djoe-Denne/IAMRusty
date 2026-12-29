use hive_application::command::custody::CustodyHandler;
pub use hive_application::command::custody::{
    ProjectCommand, ProjectOperation, ProjectRequest, ProjectResult,
};
pub use hive_application::command::directory::{
    ProjectAccess, ProjectDecision, ProjectReadBatchQuery, ProjectReadQuery,
};
use hive_application::command::work_connection::WorkAdministrationHandler;
pub use hive_application::usecase::account_lifecycle::OrganizationLifecycleUseCase;
use hive_application::usecase::directory_enrollment::DirectoryEnrollmentCoordinator;
use hive_application::usecase::directory_policy::{DirectoryChecker, DirectoryPolicy, Peers};
pub use hive_domain::port::account_lifecycle::{
    ManifestoOrgArchiveClient, OrgLifecycleError, OrgPendingTransfer, OrgResponsibilityItem,
    OrgSuccessionCandidate, OrgTransferRole,
};
pub use hive_domain::port::custody::{MaterialPart, Purpose as MaterialPurpose};
use hive_domain::port::directory::DirectoryClient;
use hive_domain::port::invitation::VerifiedAddress;
use hive_domain::port::service::directory_enrollment::IamEnrollmentFence;
use hive_domain::port::work_connection::IamWorkConnectionClient;
use hive_infra::{
    iam::work_connection::HttpWorkConnectionClient,
    repository::work_administration::WriterAdministration,
};
use std::sync::Arc;

use axum::Router;

// Hive
use hive_application::organization_admission::SharedBudget;
use hive_application::{
    ExternalLinkUseCaseImpl, HiveCommandRegistryFactory, HiveCommandRegistryParams,
    InvitationUseCaseImpl, MemberUseCaseImpl, OrganizationUseCaseImpl, RoleUseCaseImpl,
    SyncJobUseCaseImpl,
};
use hive_configuration::AppConfig;
use hive_domain::service::{
    external_provider_service::ExternalProviderServiceImpl,
    invitation_service::InvitationServiceImpl, member_service::MemberServiceImpl,
    organization_service::OrganizationServiceImpl, role_service::RoleServiceImpl,
    sync_service::SyncServiceImpl,
};
use hive_http::{create_app_routes, create_router};
use hive_infra::organization_admission::Client as AdmissionClient;
use hive_infra::{
    external_provider::external_provider_client::HttpExternalProviderClient,
    iam::{compose_workload_identity, HttpIamOrganizationSignerClient},
    repository::{
        ExternalLinkReadRepositoryImpl, ExternalLinkRepositoryImpl,
        ExternalLinkWriteRepositoryImpl, ExternalProviderReadRepositoryImpl,
        ExternalProviderRepositoryImpl, ExternalProviderWriteRepositoryImpl,
        MemberRoleReadRepositoryImpl, MemberRoleRepositoryImpl, MemberRoleWriteRepositoryImpl,
        OrganizationInvitationReadRepositoryImpl, OrganizationInvitationRepositoryImpl,
        OrganizationInvitationWriteRepositoryImpl, OrganizationMemberReadRepositoryImpl,
        OrganizationMemberRepositoryImpl, OrganizationMemberWriteRepositoryImpl,
        OrganizationReadRepositoryImpl, OrganizationRepositoryImpl,
        OrganizationWriteRepositoryImpl, PermissionReadRepositoryImpl, PermissionRepositoryImpl,
        ResourceReadRepositoryImpl, ResourceRepositoryImpl, RolePermissionReadRepositoryImpl,
        RolePermissionRepositoryImpl, RolePermissionWriteRepositoryImpl, SyncJobReadRepositoryImpl,
        SyncJobRepositoryImpl, SyncJobWriteRepositoryImpl,
    },
    HiveErrorMapper, HiveOutboxPublisher, HiveOutboxUnitOfWorkImpl,
};

// Rustycog
use readiness::{attach_ready, create_signaled_multi_queue_event_publisher, ReadinessProbe};
use rustycog::command::GenericCommandService;
use rustycog::config::ServerConfig;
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
use anyhow::Error;

type ApplicationUseCases = (
    Arc<dyn hive_application::OrganizationUseCase>,
    Arc<dyn hive_application::MemberUseCase>,
    Arc<dyn hive_application::InvitationUseCase>,
    Arc<dyn hive_application::ExternalLinkUseCase>,
    Arc<dyn hive_application::SyncJobUseCase>,
    Arc<dyn hive_application::RoleUseCase>,
    Arc<dyn hive_domain::port::service::IamOrganizationSignerClient>,
    Arc<dyn hive_domain::OrganizationRepository>,
);

type DomainServices = (
    Arc<dyn hive_domain::service::OrganizationService>,
    Arc<dyn hive_domain::service::MemberService>,
    Arc<dyn hive_domain::service::InvitationService>,
    Arc<dyn hive_domain::service::ExternalProviderService>,
    Arc<dyn hive_domain::service::RoleService>,
    Arc<dyn hive_domain::service::SyncService>,
    Arc<dyn hive_domain::port::service::IamOrganizationSignerClient>,
    Arc<dyn hive_domain::OrganizationRepository>,
);

type RepositoryBundle = (
    Arc<OrganizationRepositoryImpl>,
    Arc<OrganizationMemberRepositoryImpl>,
    Arc<OrganizationInvitationRepositoryImpl>,
    Arc<ExternalLinkRepositoryImpl>,
    Arc<ExternalProviderRepositoryImpl>,
    Arc<SyncJobRepositoryImpl>,
    Arc<ResourceRepositoryImpl>,
    Arc<PermissionRepositoryImpl>,
    Arc<RolePermissionRepositoryImpl>,
    Arc<MemberRoleRepositoryImpl>,
    Arc<HttpExternalProviderClient>,
    Arc<dyn hive_domain::port::service::IamOrganizationSignerClient>,
);

/// IAM organization-signer port used by Hive (HTTP or `InProcess`).
pub type IamSignerClient = Arc<dyn hive_domain::port::service::IamOrganizationSignerClient>;

/// Host-injected outbound adapters for Hive (ADR-0104). `Default` = HTTP clients.
#[derive(Clone, Default)]
pub struct HiveOutboundOverrides {
    pub verified_address: Option<Arc<dyn VerifiedAddress>>,
    /// Dedicated source registration, reports and current access evidence.
    pub directory: Option<Arc<dyn DirectoryClient>>,
    pub iam_work_connections: Option<Arc<dyn IamWorkConnectionClient>>,
    /// Dedicated close capability; not an organization-signer or S01 credential.
    pub iam_enrollment_fence: Option<Arc<dyn IamEnrollmentFence>>,
    /// IAM organization-signer client. `None` → HTTP (ADR-0306).
    pub iam_organization_signer: Option<IamSignerClient>,
    /// Manifesto organization-project archive cascade port (ADR-0104 / ADR-0425).
    pub manifesto_archive: Option<Arc<dyn ManifestoOrgArchiveClient>>,
}

/// Application context for dependency injection
pub struct Application {
    organization_budget: SharedBudget,
    pub config: AppConfig,
    pub state: AppState,
    pub outbox_dispatcher: Arc<OutboxDispatcher<DomainError>>,
    pub readiness: Arc<ReadinessProbe>,
    organization_lifecycle: Arc<OrganizationLifecycleUseCase>,
    directory_enrollment: Option<Arc<DirectoryEnrollmentCoordinator>>,
    private_routes: Option<Router>,
    wake_publisher: Option<authorization_journal::wake::WakePublisher>,
    wake_subscriber: Option<Arc<authorization_journal::wake::WakeSubscriber>>,
    wake_shutdown: tokio::sync::watch::Sender<bool>,
}

impl Application {
    /// Create a new application instance with all dependencies.
    ///
    /// # Errors
    ///
    /// Returns an error if database, event publisher, auth, or `OpenFGA` setup fails.
    pub async fn new(config: AppConfig, overrides: HiveOutboundOverrides) -> Result<Self, Error> {
        let client = AdmissionClient::from_env().map_err(Error::msg)?;
        Box::pin(Self::assemble(config, overrides, client, false)).await
    }

    async fn with_organization_admission(
        config: AppConfig,
        overrides: HiveOutboundOverrides,
        client: AdmissionClient,
    ) -> Result<Self, Error> {
        Box::pin(Self::assemble(config, overrides, client, false)).await
    }

    async fn assemble(
        config: AppConfig,
        overrides: HiveOutboundOverrides,
        client: AdmissionClient,
        record_only: bool,
    ) -> Result<Self, Error> {
        tracing::info!("Initializing Hive application...");
        let iam_signer_client = overrides.iam_organization_signer;

        let (user_id_extractor, principal_policy) = principal_verifier(&config)?;

        // Setup database connection
        let db = setup_database(&config).await?;
        let db_write = db.get_write_connection();
        let organization_budget = client.bind(db_write.clone());
        let raw_checker: Arc<dyn PermissionChecker> = Arc::new(
            OpenFgaPermissionChecker::new(config.openfga.clone())
                .map_err(|e| anyhow::anyhow!("Invalid OpenFGA configuration: {e}"))?,
        );
        let (directory_enrollment, directory_policy, work_administration) =
            setup_directory_and_work(
                &config,
                &db_write,
                &organization_budget,
                &raw_checker,
                &principal_policy,
                overrides.iam_enrollment_fence,
                overrides.directory,
                overrides.iam_work_connections,
            )
            .await?;

        let (event_publisher, outbox_dispatcher, route_live, signaled_status, signaled_transport) =
            setup_hive_outbox(&config, &db).await?;

        let custody = setup_custody(&db, &config, directory_policy.clone()).await?;
        let invitations = invitation_setup(
            &config,
            overrides.verified_address,
            route_live || record_only,
        )?;
        let authz_runtime =
            setup_authorization(&config, db_write.clone(), raw_checker, &principal_policy)?;
        let (organization_lifecycle, private_routes) = setup_account_lifecycle(
            &config,
            db_write.clone(),
            overrides.manifesto_archive,
            authz_runtime.wake.clone(),
            authz_runtime.private_routes,
        )?;
        let use_cases = setup_application(
            &db,
            &config,
            event_publisher,
            iam_signer_client,
            principal_policy,
            directory_policy.clone(),
            invitations,
            authz_runtime.wake.clone(),
        )?;

        let command_service = setup_commands(
            &config,
            use_cases,
            work_administration,
            custody,
            organization_lifecycle.clone(),
        );

        let permission_checker = Arc::new(DirectoryChecker {
            policy: directory_policy,
            independent: authz_runtime.checker,
        });
        let state = AppState::new(command_service, user_id_extractor, permission_checker);
        let readiness = Arc::new(
            ReadinessProbe::new("hive")
                .with_database(db_write)
                .with_publisher(signaled_status, Some(signaled_transport)),
        );

        tracing::info!("Hive application initialized successfully");

        Ok(Self {
            organization_budget,
            config,
            state,
            outbox_dispatcher,
            readiness,
            organization_lifecycle,
            directory_enrollment,
            private_routes,
            wake_publisher: authz_runtime.wake,
            wake_subscriber: authz_runtime.subscriber,
            wake_shutdown: authz_runtime.shutdown,
        })
    }

    /// Authoritative account-lifecycle capability for the monolith's IAM/Manifesto bridges.
    #[must_use]
    pub fn account_lifecycle(&self) -> Arc<OrganizationLifecycleUseCase> {
        self.organization_lifecycle.clone()
    }

    /// Internal resume capability shared with the directory administration command.
    #[must_use]
    pub fn directory_enrollment(&self) -> Option<&DirectoryEnrollmentCoordinator> {
        self.directory_enrollment.as_deref()
    }

    /// Authoritative decision capability for the monolith's project boundary.
    #[must_use]
    pub fn project_access(&self) -> ProjectAccess {
        ProjectAccess::new(self.state.command_service.clone())
    }

    /// Start the HTTP server.
    ///
    /// # Errors
    ///
    /// Returns an error if the HTTP server or outbox dispatcher fails, or if a
    /// background task panics.
    pub async fn run(self, server_config: ServerConfig) -> Result<(), Error> {
        tracing::info!("Starting Hive HTTP server...");

        let mut server_handle = {
            let state = self.state.clone();
            let probe = self.readiness.clone();
            let budget = self.organization_budget.clone();
            let directory = self.config.directory_enrollment.clone();
            let private_routes = self.private_routes.clone();
            tokio::spawn(async move {
                if directory.provisioning
                    || directory.project_peer.is_some()
                    || private_routes.is_some()
                {
                    let peer = if directory.provisioning || directory.project_peer.is_some() {
                        Some(
                            directory
                                .project_peer
                                .ok_or_else(|| Error::msg("Missing project decision peer"))?,
                        )
                    } else {
                        None
                    };
                    return hive_http::serve_with_private(
                        state,
                        server_config,
                        probe,
                        peer,
                        private_routes,
                        budget,
                    )
                    .await;
                }
                create_app_routes(state, server_config, probe, budget)
                    .await
                    .map_err(|e| anyhow::anyhow!("Server startup failed: {e}"))
            })
        };

        let background_tasks = self.start_background_tasks();
        let mut background_handle = tokio::spawn(async move {
            let mut join_set = tokio::task::JoinSet::new();
            for task in background_tasks {
                join_set.spawn(async move {
                    task.await.map_err(|error| {
                        anyhow::anyhow!("Hive background task panicked: {error}")
                    })?
                });
            }
            while let Some(result) = join_set.join_next().await {
                result.map_err(|error| {
                    anyhow::anyhow!("Hive background task monitor panicked: {error}")
                })??;
            }
            Ok::<(), Error>(())
        });

        let result: Result<(), Error> = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Shutdown signal received; stopping Hive runtime");
                Ok(())
            }
            result = &mut background_handle => {
                match result {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(error),
                    Err(error) => Err(anyhow::anyhow!("Hive background supervisor panicked: {error}")),
                }
            }
            result = &mut server_handle => {
                match result {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(error),
                    Err(error) => Err(anyhow::anyhow!("Hive HTTP server task panicked: {error}")),
                }
            }
        };

        self.stop_background_tasks().await;
        if !background_handle.is_finished() {
            background_handle.abort();
        }
        if !server_handle.is_finished() {
            server_handle.abort();
        }
        let _ = background_handle.await;
        let _ = server_handle.await;

        result
    }

    pub fn router(&self) -> Router {
        let routes = create_router(self.state.clone())
            .layer(axum::Extension(self.organization_budget.clone()));
        attach_ready(routes, self.readiness.clone())
    }

    #[must_use]
    pub fn readiness(&self) -> Arc<ReadinessProbe> {
        self.readiness.clone()
    }

    #[must_use]
    pub fn start_background_tasks(&self) -> Vec<tokio::task::JoinHandle<anyhow::Result<()>>> {
        let dispatcher = self.outbox_dispatcher.clone();
        let mut tasks = vec![tokio::spawn(async move {
            dispatcher
                .start()
                .await
                .map_err(|e| anyhow::anyhow!("Hive outbox dispatcher failed: {e}"))
        })];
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
        if let Err(e) = self.outbox_dispatcher.stop().await {
            tracing::error!("Failed to stop Hive outbox dispatcher: {e}");
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn setup_directory_and_work(
    config: &AppConfig,
    db_write: &Arc<sea_orm::DatabaseConnection>,
    organization_budget: &SharedBudget,
    raw_checker: &Arc<dyn PermissionChecker>,
    principal_policy: &Arc<rustycog::permission::PrincipalPolicy>,
    iam_enrollment_fence: Option<Arc<dyn IamEnrollmentFence>>,
    directory: Option<Arc<dyn DirectoryClient>>,
    iam_work_connections: Option<Arc<dyn IamWorkConnectionClient>>,
) -> Result<
    (
        Option<Arc<DirectoryEnrollmentCoordinator>>,
        Arc<DirectoryPolicy>,
        WorkAdministrationHandler,
    ),
    Error,
> {
    let writer = Arc::new(WriterAdministration(db_write.clone()));
    let directory_enrollment = enrollment_coordinator(config, writer.clone(), iam_enrollment_fence)
        .await?
        .map(Arc::new);
    let directory_policy = Arc::new(DirectoryPolicy {
        budget: organization_budget.clone(),
        writer: writer.clone(),
        peers: directory_peers(config, directory_enrollment.clone(), directory).await?,
        uncached: raw_checker.clone(),
        policy: principal_policy.clone(),
    });
    let work_administration = WorkAdministrationHandler {
        budget: organization_budget.clone(),
        iam: work_client(config, iam_work_connections)?,
        writer,
        uncached: raw_checker.clone(),
        policy: principal_policy.clone(),
    };
    Ok((directory_enrollment, directory_policy, work_administration))
}

/// Setup database connection
async fn setup_database(config: &AppConfig) -> Result<DbConnectionPool, Error> {
    tracing::info!("Connecting to database");

    // Setup database connection pool
    let db_pool = DbConnectionPool::new(&config.database).await?;
    let read_conn =
        (!config.database.read_replicas.is_empty()).then(|| db_pool.get_read_connection());
    tenant_vault::enforce_process_postgres_role(
        "hive",
        db_pool.get_write_connection().as_ref(),
        read_conn.as_deref(),
    )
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

fn principal_verifier(
    config: &AppConfig,
) -> anyhow::Result<(UserIdExtractor, Arc<rustycog::permission::PrincipalPolicy>)> {
    let extractor = UserIdExtractor::new(platform_user_auth::resource_auth_config(
        config.auth.clone(),
    ))
    .map(platform_user_auth::retire_platform_user_bearer)
    .map_err(|e| anyhow::anyhow!("Invalid auth configuration: {e}"))?;
    let policy = extractor
        .principal_policy()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("PRINCIPAL_POLICY_UNAVAILABLE"))?;
    Ok((extractor, policy))
}

async fn hive_publisher(
    config: &AppConfig,
) -> anyhow::Result<readiness::SignaledPublisher<DomainError>> {
    Ok(create_signaled_multi_queue_event_publisher(
        "hive",
        &config.queue,
        None,
        Arc::new(HiveErrorMapper),
    )
    .await?)
}

struct InvitationSetup {
    addresses: Option<Arc<dyn VerifiedAddress>>,
    key: Option<delivery_envelope::SealingKey>,
}

fn invitation_route(config: &AppConfig) -> bool {
    let rustycog::config::QueueConfig::Sqs(sqs) = &config.queue else {
        return false;
    };
    sqs.queues.get("invitation_created").is_some_and(|targets| {
        matches!(targets.as_slice(), [name] if name == "telegraph-events" || name == "test-telegraph-events")
    })
}

fn invitation_setup(
    config: &AppConfig,
    injected: Option<Arc<dyn VerifiedAddress>>,
    available: bool,
) -> anyhow::Result<InvitationSetup> {
    let addresses: Option<Arc<dyn VerifiedAddress>> = match (injected, &config.verified_address) {
        (Some(port), _) => Some(port),
        (None, Some(source)) => Some(Arc::new(
            hive_infra::iam::verified_address::HttpVerifiedAddress::from_config(source)
                .map_err(Error::msg)?,
        )),
        (None, None) => None,
    };
    let parsed = config
        .delivery_public_key
        .as_deref()
        .map(delivery_envelope::SealingKey::from_base64)
        .transpose()?;
    let key = (available && addresses.is_some())
        .then_some(parsed)
        .flatten();
    Ok(InvitationSetup { addresses, key })
}

/// Setup use cases with their dependencies
#[allow(clippy::too_many_arguments)]
fn setup_application(
    db: &DbConnectionPool,
    config: &AppConfig,
    event_publisher: Arc<dyn EventPublisher<DomainError>>,
    iam_signer_client: Option<IamSignerClient>,
    principal_policy: Arc<rustycog::permission::PrincipalPolicy>,
    directory: Arc<DirectoryPolicy>,
    invitations: InvitationSetup,
    wake: Option<authorization_journal::wake::WakePublisher>,
) -> Result<ApplicationUseCases, Error> {
    let outbox_unit_of_work = Arc::new(
        HiveOutboxUnitOfWorkImpl::new(db.clone(), OutboxRecorder)
            .with_delivery(invitations.key)
            .with_organization_budget(directory.budget.clone())
            .with_wake(wake),
    );
    let (
        organization_service,
        member_service,
        invitation_service,
        external_provider_service,
        role_service,
        sync_service,
        iam_signer_client,
        organization_repo,
    ) = setup_domain(
        db,
        config,
        iam_signer_client,
        principal_policy,
        outbox_unit_of_work.clone(),
    )?;

    // Create organization use case
    let organization_usecase = Arc::new(
        OrganizationUseCaseImpl::new_with_outbox_unit_of_work(
            organization_service.clone(),
            member_service.clone(),
            event_publisher.clone(),
            outbox_unit_of_work.clone(),
        )
        .with_directory(directory.clone()),
    );

    // Create member use case
    let member_usecase = Arc::new(MemberUseCaseImpl::new_with_outbox_unit_of_work(
        member_service.clone(),
        organization_service.clone(),
        event_publisher.clone(),
        outbox_unit_of_work.clone(),
    ));

    // Create invitation use case
    let invitation_usecase = Arc::new(InvitationUseCaseImpl::new(
        invitation_service,
        outbox_unit_of_work.clone(),
        member_service,
        organization_service,
        directory,
        invitations.addresses,
    ));

    // Create external link use case
    let external_link_usecase = Arc::new(ExternalLinkUseCaseImpl::new_with_outbox_unit_of_work(
        external_provider_service.clone(),
        event_publisher.clone(),
        outbox_unit_of_work.clone(),
    ));

    // Create sync job use case
    let sync_job_usecase = Arc::new(SyncJobUseCaseImpl::new_with_outbox_unit_of_work(
        sync_service.clone(),
        event_publisher,
        outbox_unit_of_work,
    ));

    let role_usecase = Arc::new(RoleUseCaseImpl::new(role_service));

    Ok((
        organization_usecase,
        member_usecase,
        invitation_usecase,
        external_link_usecase,
        sync_job_usecase,
        role_usecase,
        iam_signer_client,
        organization_repo,
    ))
}

fn setup_domain(
    db: &DbConnectionPool,
    config: &AppConfig,
    iam_signer_client: Option<IamSignerClient>,
    principal_policy: Arc<rustycog::permission::PrincipalPolicy>,
    issuer: Arc<dyn hive_domain::port::invitation::InvitationIssuer>,
) -> Result<DomainServices, Error> {
    let (
        organization_repo,
        member_repo,
        invitation_repo,
        external_link_repo,
        external_provider_repo,
        sync_job_repo,
        resource_repo,
        permission_repo,
        role_permission_repo,
        member_role_repo,
        provider_client,
        iam_signer_client,
    ) = setup_infra(db, config, iam_signer_client)?;

    let role_service = Arc::new(RoleServiceImpl::new(
        member_role_repo,
        resource_repo,
        permission_repo,
        role_permission_repo,
    ));

    let member_service = Arc::new(MemberServiceImpl::new(
        member_repo,
        organization_repo.clone(),
        role_service.clone(),
    ));

    let organization_service = Arc::new(OrganizationServiceImpl::new(
        organization_repo.clone(),
        member_service.clone(),
        role_service.clone(),
    ));

    let invitation_service = Arc::new(InvitationServiceImpl::new(
        invitation_repo,
        organization_service.clone(),
        issuer,
    ));

    let external_provider_service = Arc::new(ExternalProviderServiceImpl::new(
        organization_repo.clone(),
        external_link_repo.clone(),
        external_provider_repo,
        provider_client.clone(),
    ));

    let sync_service = Arc::new(SyncServiceImpl::new(
        sync_job_repo,
        external_link_repo,
        organization_repo.clone(),
        organization_service.clone(),
        invitation_service.clone(),
        provider_client,
        principal_policy,
    ));

    let organization_repo_dyn: Arc<dyn hive_domain::OrganizationRepository> = organization_repo;
    let iam_signer_dyn: Arc<dyn hive_domain::port::service::IamOrganizationSignerClient> =
        iam_signer_client;

    Ok((
        organization_service,
        member_service,
        invitation_service,
        external_provider_service,
        role_service,
        sync_service,
        iam_signer_dyn,
        organization_repo_dyn,
    ))
}

async fn setup_custody(
    db: &DbConnectionPool,
    config: &AppConfig,
    directory: Arc<DirectoryPolicy>,
) -> Result<Arc<CustodyHandler>, Error> {
    let writer = db.get_write_connection();
    let profiles = config.custody.clone();
    let store = tokio::task::spawn_blocking(move || {
        hive_infra::custody::ProtectedStore::new(writer, &profiles)
    })
    .await?
    .map_err(|_| Error::msg("Invalid organization custody profiles"))?;
    Ok(Arc::new(CustodyHandler {
        directory,
        store: Arc::new(store),
    }))
}

async fn setup_hive_outbox(
    config: &AppConfig,
    db: &DbConnectionPool,
) -> Result<
    (
        Arc<dyn EventPublisher<DomainError>>,
        Arc<OutboxDispatcher<DomainError>>,
        bool,
        readiness::ComponentStatus,
        Arc<rustycog::events::ConcreteEventPublisher>,
    ),
    Error,
> {
    let signaled = hive_publisher(config).await?;
    let route_live = matches!(&signaled.status, readiness::ComponentStatus::Live { .. })
        && invitation_route(config);
    let event_publisher = signaled.publisher;
    let outbox_dispatcher = Arc::new(OutboxDispatcher::new(
        db.clone(),
        Arc::new(HiveOutboxPublisher::new(
            event_publisher.clone(),
            route_live,
        )),
        OutboxConfig::default(),
    ));
    Ok((
        event_publisher,
        outbox_dispatcher,
        route_live,
        signaled.status,
        signaled.transport,
    ))
}

fn setup_account_lifecycle(
    config: &AppConfig,
    db_write: Arc<sea_orm::DatabaseConnection>,
    injected_manifesto: Option<Arc<dyn ManifestoOrgArchiveClient>>,
    wake: Option<authorization_journal::wake::WakePublisher>,
    mut private_routes: Option<Router>,
) -> Result<(Arc<OrganizationLifecycleUseCase>, Option<Router>), Error> {
    let manifesto_archive = resolve_manifesto_archive(config, injected_manifesto)?;
    let lifecycle_repo = Arc::new(
        hive_infra::repository::account_lifecycle::PostgresOrganizationLifecycleRepository::new(
            db_write, wake,
        ),
    );
    let organization_lifecycle = Arc::new(OrganizationLifecycleUseCase::new(
        lifecycle_repo,
        manifesto_archive,
    ));
    if let Some(ref iam_san) = config.account_lifecycle.iam_peer_san {
        let lifecycle_routes =
            hive_http::handlers::account_lifecycle::internal_account_lifecycle_routes(
                organization_lifecycle.clone(),
                iam_san,
            );
        private_routes = Some(match private_routes {
            Some(existing) => existing.merge(lifecycle_routes),
            None => lifecycle_routes,
        });
    }
    Ok((organization_lifecycle, private_routes))
}

fn resolve_manifesto_archive(
    config: &AppConfig,
    injected: Option<Arc<dyn ManifestoOrgArchiveClient>>,
) -> Result<Arc<dyn ManifestoOrgArchiveClient>, Error> {
    if let Some(client) = injected {
        return Ok(client);
    }
    if let Some(ref base_url) = config.account_lifecycle.manifesto_base_url {
        if !base_url.trim().is_empty() {
            let http =
                hive_infra::repository::account_lifecycle::HttpManifestoOrgArchiveClient::new(
                    base_url,
                    config.account_lifecycle.timeout_seconds,
                    config.account_lifecycle.manifesto_ca_file.as_deref(),
                    config
                        .account_lifecycle
                        .manifesto_client_cert_file
                        .as_deref(),
                    config
                        .account_lifecycle
                        .manifesto_client_key_file
                        .as_deref(),
                )?;
            return Ok(Arc::new(http));
        }
    }
    Ok(Arc::new(
        hive_infra::repository::account_lifecycle::UnavailableManifestoOrgArchiveClient,
    ))
}

fn setup_commands(
    config: &AppConfig,
    use_cases: ApplicationUseCases,
    work_administration: WorkAdministrationHandler,
    custody: Arc<CustodyHandler>,
    organization_lifecycle: Arc<OrganizationLifecycleUseCase>,
) -> Arc<GenericCommandService> {
    let (
        organization_usecase,
        member_usecase,
        invitation_usecase,
        external_link_usecase,
        sync_job_usecase,
        role_usecase,
        iam_signer_client,
        organization_repo,
    ) = use_cases;
    let registry = HiveCommandRegistryFactory::create_hive_registry(
        HiveCommandRegistryParams {
            directory: custody.directory.clone(),
            custody,
            work_administration,
            organization_usecase,
            member_usecase,
            invitation_usecase,
            external_link_usecase,
            sync_job_usecase,
            role_usecase,
            iam_signer_client,
            organization_repo,
            organization_lifecycle,
        },
        &config.command,
    );
    Arc::new(GenericCommandService::new(Arc::new(registry)))
}

struct HiveAuthorizationRuntime {
    checker: Arc<dyn PermissionChecker>,
    private_routes: Option<Router>,
    wake: Option<authorization_journal::wake::WakePublisher>,
    subscriber: Option<Arc<authorization_journal::wake::WakeSubscriber>>,
    shutdown: tokio::sync::watch::Sender<bool>,
}

fn to_wake_config(
    cfg: &hive_configuration::WakeRedisConfig,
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
    raw_checker: Arc<dyn PermissionChecker>,
    principal_policy: &rustycog::permission::PrincipalPolicy,
) -> Result<HiveAuthorizationRuntime, Error> {
    use authorization_journal::{
        private::{hive_routes, DnsSanPeerVerifier},
        wake::{FeedSource, NotifyingProjection, WakePublisher, WakeSubscriber},
        writer, Binding, Writer,
    };

    let (shutdown, _) = tokio::sync::watch::channel(false);
    let Some(authz) = &config.authorization else {
        return Ok(HiveAuthorizationRuntime {
            checker: metered_checker(raw_checker, config.openfga.cache_ttl_seconds),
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
            .map_err(|_| Error::msg("Invalid Hive authorization wake Redis configuration"))?,
        None => WakePublisher::local_only(),
    };
    let authority = Arc::new(hive_infra::authorization::HiveAuthorizationAuthority::new(
        db_write.clone(),
    ));
    let feed = writer::feed(db_write.clone(), Writer::Hive);
    let projection = Arc::new(NotifyingProjection::new(
        writer::projection(db_write, Writer::Hive),
        wake.clone(),
    ));
    let verifier = Arc::new(
        DnsSanPeerVerifier::for_auth_config(
            authz.sentinel_san.clone(),
            authz.manifesto_san.clone(),
            &config.auth,
        )
        .map_err(|_| Error::msg("Invalid Hive authorization peer SAN configuration"))?,
    );
    let routes = hive_routes(
        binding,
        verifier,
        projection,
        feed.clone(),
        authority.clone(),
    )
    .map_err(|_| Error::msg("Invalid Hive private authorization routes"))?;
    let seconds = config.openfga.cache_ttl_seconds.unwrap_or(15);
    let (checker, subscriber) = if let Some(cfg) = wake_cfg {
        let (scoped, invalidator) = CachedPermissionChecker::with_invalidation(
            raw_checker,
            Duration::from_secs(seconds),
            10_000,
            authority,
        );
        let sub = WakeSubscriber::new(
            &cfg,
            vec![FeedSource {
                writer: Writer::Hive,
                feed,
                channel: cfg.channel.clone(),
                local_wake: Some(wake.local_notifier()),
            }],
            principal_policy.clone(),
            invalidator,
        )
        .map_err(|_| Error::msg("Invalid Hive authorization wake subscriber"))?;
        let fenced = sub.wrap_checker(Arc::new(scoped));
        (
            Arc::new(MetricsPermissionChecker::new(fenced)) as Arc<dyn PermissionChecker>,
            Some(Arc::new(sub)),
        )
    } else {
        (
            metered_checker(raw_checker, config.openfga.cache_ttl_seconds),
            None,
        )
    };
    Ok(HiveAuthorizationRuntime {
        checker,
        private_routes: Some(routes),
        wake: Some(wake),
        subscriber,
        shutdown,
    })
}

fn metered_checker(
    checker: Arc<dyn PermissionChecker>,
    ttl: Option<u64>,
) -> Arc<dyn PermissionChecker> {
    let seconds = ttl.unwrap_or(15);
    let inner: Arc<dyn PermissionChecker> = if seconds == 0 {
        checker
    } else {
        Arc::new(CachedPermissionChecker::new(
            checker,
            Duration::from_secs(seconds),
            10_000,
        ))
    };
    Arc::new(MetricsPermissionChecker::new(inner))
}

fn work_client(
    config: &AppConfig,
    injected: Option<Arc<dyn IamWorkConnectionClient>>,
) -> Result<Option<Arc<dyn IamWorkConnectionClient>>, Error> {
    if !config.work_administration_enabled {
        return Ok(None);
    }
    if let Some(client) = injected {
        return Ok(Some(client));
    }
    Ok(Some(Arc::new(
        HttpWorkConnectionClient::from_config(config).map_err(Error::msg)?,
    )))
}

async fn directory_peers(
    config: &AppConfig,
    coordinator: Option<Arc<DirectoryEnrollmentCoordinator>>,
    injected: Option<Arc<dyn DirectoryClient>>,
) -> Result<Option<Peers>, Error> {
    if !config.directory_enrollment.provisioning {
        return Ok(None);
    }
    let coordinator =
        coordinator.ok_or_else(|| Error::msg("Directory provisioning requires IAM enrollment"))?;
    let directory = if let Some(client) = injected {
        client
    } else {
        let config = config.clone();
        let client = tokio::task::spawn_blocking(move || {
            hive_infra::work_directory::HttpDirectory::from_config(&config)
        })
        .await
        .map_err(|_| Error::msg("Directory transport setup failed"))?
        .map_err(Error::msg)?;
        Arc::new(client)
    };
    Ok(Some(Peers {
        coordinator,
        directory,
    }))
}

async fn enrollment_coordinator(
    config: &AppConfig,
    writer: Arc<WriterAdministration>,
    injected: Option<Arc<dyn IamEnrollmentFence>>,
) -> Result<Option<DirectoryEnrollmentCoordinator>, Error> {
    if !config.directory_enrollment.enabled {
        return Ok(None);
    }
    let adapter = if let Some(adapter) = injected {
        adapter
    } else {
        let config = config.clone();
        let adapter = tokio::task::spawn_blocking(move || {
            hive_infra::iam::directory_enrollment::HttpIamEnrollmentFence::from_config(&config)
        })
        .await
        .map_err(|_| Error::msg("Directory enrollment transport setup failed"))?
        .map_err(Error::msg)?;
        Arc::new(adapter)
    };
    Ok(Some(DirectoryEnrollmentCoordinator::new(writer, adapter)))
}

/// Resolve IAM organization-signer client (ADR-0306).
///
/// Without injection → HTTP adapter. With setter → injected capability (`InProcess`).
///
/// Returns `(client, used_injected)` so unit tests can prove the transport choice.
pub(crate) fn resolve_iam_signer_client(
    config: &AppConfig,
    injected: Option<IamSignerClient>,
) -> Result<(IamSignerClient, bool), Error> {
    // InProcess / injected capability: never compose WIF (ADR-0306 / 0307).
    if let Some(client) = injected {
        return Ok((client, true));
    }
    if config.server.tls_enabled
        && !config.server.tls_client_ca_path.trim().is_empty()
        && config.iam_service.base_url.starts_with("https://")
    {
        let http = Arc::new(HttpIamOrganizationSignerClient::from_mtls(
            &config.iam_service.base_url,
            &config.server.tls_cert_path,
            &config.server.tls_key_path,
            &config.server.tls_client_ca_path,
            config.iam_service.timeout_seconds,
        )?) as IamSignerClient;
        return Ok((http, false));
    }
    let iam_workload = compose_workload_identity(
        config.iam_service.workload.as_ref(),
        &config.iam_service.api_key,
        "iam-internal-token",
    )?;
    let http = Arc::new(HttpIamOrganizationSignerClient::with_workload(
        &config.iam_service.base_url,
        "iam-internal-token",
        iam_workload,
        config.iam_service.timeout_seconds,
    )?) as IamSignerClient;
    Ok((http, false))
}

/// Setup repositories
fn setup_infra(
    db: &DbConnectionPool,
    config: &AppConfig,
    iam_signer_override: Option<IamSignerClient>,
) -> Result<RepositoryBundle, Error> {
    tracing::info!("Setting up repositories...");

    let organization_read_repo = OrganizationReadRepositoryImpl::new(db.get_read_connection());
    let organization_write_repo = OrganizationWriteRepositoryImpl::new(db.get_write_connection());
    let organization_repo = OrganizationRepositoryImpl::new(
        Arc::new(organization_read_repo),
        Arc::new(organization_write_repo),
    );
    let organization_member_read_repo =
        OrganizationMemberReadRepositoryImpl::new(db.get_read_connection());
    let organization_member_write_repo =
        OrganizationMemberWriteRepositoryImpl::new(db.get_write_connection());
    let member_repo = OrganizationMemberRepositoryImpl::new(
        Arc::new(organization_member_read_repo),
        Arc::new(organization_member_write_repo),
    );

    let invitation_read_repo =
        OrganizationInvitationReadRepositoryImpl::new(db.get_read_connection());
    let invitation_write_repo =
        OrganizationInvitationWriteRepositoryImpl::new(db.get_write_connection());
    let invitation_repo = OrganizationInvitationRepositoryImpl::new(
        Arc::new(invitation_read_repo),
        Arc::new(invitation_write_repo),
    );

    let external_link_read_repo = ExternalLinkReadRepositoryImpl::new(db.get_read_connection());
    let external_link_write_repo = ExternalLinkWriteRepositoryImpl::new(db.get_write_connection());
    let external_link_repo = ExternalLinkRepositoryImpl::new(
        Arc::new(external_link_read_repo),
        Arc::new(external_link_write_repo),
    );

    let external_provider_read_repo =
        ExternalProviderReadRepositoryImpl::new(db.get_read_connection());
    let external_provider_write_repo =
        ExternalProviderWriteRepositoryImpl::new(db.get_write_connection());
    let external_provider_repo = ExternalProviderRepositoryImpl::new(
        Arc::new(external_provider_read_repo),
        Arc::new(external_provider_write_repo),
    );

    let sync_job_read_repo = SyncJobReadRepositoryImpl::new(db.get_read_connection());
    let sync_job_write_repo = SyncJobWriteRepositoryImpl::new(db.get_write_connection());
    let sync_job_repo =
        SyncJobRepositoryImpl::new(Arc::new(sync_job_read_repo), Arc::new(sync_job_write_repo));

    let resource_read_repo = ResourceReadRepositoryImpl::new(db.get_read_connection());
    let resource_repo = ResourceRepositoryImpl::new(Arc::new(resource_read_repo));

    let permission_read_repo = PermissionReadRepositoryImpl::new(db.get_read_connection());
    let permission_repo = PermissionRepositoryImpl::new(Arc::new(permission_read_repo));

    let role_permission_read_repo = RolePermissionReadRepositoryImpl::new(db.get_read_connection());
    let role_permission_write_repo =
        RolePermissionWriteRepositoryImpl::new(db.get_write_connection());
    let role_permission_repo = RolePermissionRepositoryImpl::new(
        Arc::new(role_permission_read_repo),
        Arc::new(role_permission_write_repo),
    );

    let member_role_read_repo = MemberRoleReadRepositoryImpl::new(db.get_read_connection());
    let member_role_write_repo = MemberRoleWriteRepositoryImpl::new(db.get_write_connection());
    let member_role_repo = MemberRoleRepositoryImpl::new(
        Arc::new(member_role_read_repo),
        Arc::new(member_role_write_repo),
    );

    let provider_client = HttpExternalProviderClient::new(
        config.external_provider_service.base_url.clone(),
        config.external_provider_service.api_key.clone(),
        config.external_provider_service.timeout_seconds,
        config.external_provider_service.max_retries,
    )?;

    let (iam_signer_client, _) = resolve_iam_signer_client(config, iam_signer_override)?;

    tracing::info!("Repositories initialized");
    Ok((
        Arc::new(organization_repo),
        Arc::new(member_repo),
        Arc::new(invitation_repo),
        Arc::new(external_link_repo),
        Arc::new(external_provider_repo),
        Arc::new(sync_job_repo),
        Arc::new(resource_repo),
        Arc::new(permission_repo),
        Arc::new(role_permission_repo),
        Arc::new(member_role_repo),
        Arc::new(provider_client),
        iam_signer_client,
    ))
}

/// Application builder for Hive
pub struct AppBuilder {
    config: AppConfig,
    overrides: HiveOutboundOverrides,
    admission: Option<AdmissionClient>,
}

impl AppBuilder {
    /// Create a new app builder (default outbound transport = HTTP).
    #[must_use]
    pub const fn new(config: AppConfig) -> Self {
        Self {
            config,
            admission: None,
            overrides: HiveOutboundOverrides {
                verified_address: None,
                directory: None,
                iam_organization_signer: None,
                iam_work_connections: None,
                iam_enrollment_fence: None,
                manifesto_archive: None,
            },
        }
    }

    /// Replace the outbound-overrides bag (monolith host API, ADR-0104).
    #[must_use]
    pub fn with_outbound(mut self, bag: HiveOutboundOverrides) -> Self {
        self.overrides = bag;
        self
    }

    /// Inject an explicitly constructed Hive client. The default loads mandatory Redis settings.
    #[must_use]
    pub fn with_organization_admission(mut self, client: AdmissionClient) -> Self {
        self.admission = Some(client);
        self
    }

    /// Inject an `InProcess` (or test) IAM organization-signer client (ADR-0306).
    ///
    /// Sugar over [`Self::with_outbound`]: writes `iam_organization_signer`.
    #[must_use]
    pub fn with_iam_organization_signer_client(mut self, client: IamSignerClient) -> Self {
        self.overrides.iam_organization_signer = Some(client);
        self
    }

    /// Build the Hive application.
    ///
    /// # Errors
    ///
    /// Returns an error if application initialization fails.
    pub async fn build(self) -> Result<Application, anyhow::Error> {
        match self.admission {
            Some(client) => {
                Box::pin(Application::with_organization_admission(
                    self.config,
                    self.overrides,
                    client,
                ))
                .await
            }
            None => Box::pin(Application::new(self.config, self.overrides)).await,
        }
    }

    /// Allow isolated SQL fixtures to inspect durable intents without a live broker.
    ///
    /// # Errors
    /// Refuses an enabled transport and propagates setup failures.
    #[cfg(feature = "test-utils")]
    pub async fn build_recording_only(self) -> Result<Application, anyhow::Error> {
        anyhow::ensure!(
            !self.config.queue.is_enabled(),
            "Expected an isolated fixture"
        );
        let client = match self.admission {
            Some(client) => client,
            None => AdmissionClient::from_env().map_err(Error::msg)?,
        };
        Box::pin(Application::assemble(
            self.config,
            self.overrides,
            client,
            true,
        ))
        .await
    }
}

#[cfg(test)]
mod resolve_iam_signer_tests {
    use super::*;
    use async_trait::async_trait;
    use hive_domain::port::service::{
        ConfigureOrganizationSignerRequest, IamOrganizationSignerClient, OrganizationSignerResponse,
    };
    use uuid::Uuid;

    struct CapturingIamSigner;

    #[async_trait]
    impl IamOrganizationSignerClient for CapturingIamSigner {
        async fn configure_organization_signer(
            &self,
            _org_id: Uuid,
            _request: &ConfigureOrganizationSignerRequest,
        ) -> Result<OrganizationSignerResponse, DomainError> {
            unreachable!("resolver test must not call configure")
        }

        async fn test_organization_signer(
            &self,
            _org_id: Uuid,
        ) -> Result<OrganizationSignerResponse, DomainError> {
            unreachable!("resolver test must not call test")
        }

        async fn rotate_organization_signer(
            &self,
            _org_id: Uuid,
        ) -> Result<OrganizationSignerResponse, DomainError> {
            unreachable!("resolver test must not call rotate")
        }

        async fn disable_organization_signer(
            &self,
            _org_id: Uuid,
        ) -> Result<OrganizationSignerResponse, DomainError> {
            unreachable!("resolver test must not call disable")
        }
    }

    fn minimal_iam_config() -> AppConfig {
        let mut config = AppConfig::default();
        config.iam_service.base_url = "http://127.0.0.1:9".into();
        config.iam_service.api_key = "test-internal-token".into();
        config.iam_service.timeout_seconds = 1;
        config
    }

    #[test]
    fn resolve_iam_signer_client_default_still_http_static() {
        let config = minimal_iam_config();
        let (client, used_injected) =
            resolve_iam_signer_client(&config, None).expect("http client builds");
        assert!(!used_injected, "default transport must be HTTP");
        // Prove we did not keep a Capturing stub: a second resolve with injection
        // yields a different Arc than this default client.
        let injected: IamSignerClient = Arc::new(CapturingIamSigner);
        let (resolved, injected_flag) =
            resolve_iam_signer_client(&config, Some(injected.clone())).expect("inject");
        assert!(injected_flag);
        assert!(Arc::ptr_eq(&resolved, &injected));
        assert!(!Arc::ptr_eq(&client, &resolved));
    }

    #[test]
    fn resolve_iam_signer_client_wif_uses_injected_port() {
        use hive_configuration::{GcpWorkloadConfig, WorkloadIdentityConfig};

        // Injected InProcess → short-circuit, WIF config ignored.
        let mut config = minimal_iam_config();
        config.iam_service.workload = Some(WorkloadIdentityConfig {
            provider: Some("gcp".into()),
            aws: None,
            gcp: Some(GcpWorkloadConfig {
                token_url: "http://127.0.0.1:3000/v1/token".into(),
                subject_token_file: "config/test-oidc.jwt".into(),
                audience: "//iam.googleapis.com/projects/test".into(),
            }),
            azure: None,
        });
        let injected: IamSignerClient = Arc::new(CapturingIamSigner);
        let (resolved, used_injected) =
            resolve_iam_signer_client(&config, Some(injected.clone())).expect("inject");
        assert!(used_injected);
        assert!(
            Arc::ptr_eq(&resolved, &injected),
            "injected client must short-circuit before WIF compose"
        );

        // WIF without injection → HTTP client builds (not Static-only fail on empty api_key).
        config.iam_service.api_key.clear();
        let (http, used_injected) =
            resolve_iam_signer_client(&config, None).expect("wif http client builds");
        assert!(!used_injected);
        assert!(!Arc::ptr_eq(&http, &injected));
    }

    #[test]
    fn with_injection_uses_provided_client_not_http() {
        let config = minimal_iam_config();
        let injected: IamSignerClient = Arc::new(CapturingIamSigner);
        let (resolved, used_injected) =
            resolve_iam_signer_client(&config, Some(injected.clone())).expect("inject");
        assert!(used_injected);
        assert!(
            Arc::ptr_eq(&resolved, &injected),
            "injected client must be the one threaded into the bundle"
        );
    }
}

#[cfg(test)]
mod setup_authorization_tests {
    use super::{setup_authorization, AppConfig};
    use hive_configuration::{AuthorizationJournalConfig, WakeRedisConfig};
    use rustycog::permission::{OpenFgaPermissionChecker, PermissionChecker, PrincipalPolicy};
    use std::sync::Arc;

    fn test_config() -> AppConfig {
        let mut config = AppConfig::default();
        config.openfga.store_id = "store-test".into();
        config.openfga.authorization_model_id = Some("model-test".into());
        config.openfga.cache_ttl_seconds = Some(15);
        config.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
        config
    }

    fn write_wake_material(dir: &std::path::Path) -> (String, String) {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = params.self_signed(&key).unwrap();
        let ca_path = dir.join("ca.pem");
        let pw_path = dir.join("wake.pw");
        std::fs::write(&ca_path, ca.pem()).unwrap();
        std::fs::write(&pw_path, "secret-pass\n").unwrap();
        (
            ca_path.to_string_lossy().into_owned(),
            pw_path.to_string_lossy().into_owned(),
        )
    }

    #[test]
    fn setup_authorization_handles_disabled_local_tls_and_rejects_bad_config() {
        let mut config = test_config();
        let db = Arc::new(sea_orm::DatabaseConnection::default());
        let raw: Arc<dyn PermissionChecker> =
            Arc::new(OpenFgaPermissionChecker::new(config.openfga.clone()).unwrap());
        let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();

        let off = setup_authorization(&config, db.clone(), raw.clone(), &policy).unwrap();
        assert!(off.private_routes.is_none());
        assert!(off.wake.is_none());
        assert!(off.subscriber.is_none());

        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "envoy-mesh".into(),
            manifesto_san: None,
            wake: None,
        });
        assert!(setup_authorization(&config, db.clone(), raw.clone(), &policy).is_err());

        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "sentinel-projection".into(),
            manifesto_san: Some("manifesto-authz".into()),
            wake: None,
        });
        let local = setup_authorization(&config, db.clone(), raw.clone(), &policy).unwrap();
        assert!(local.private_routes.is_some());
        assert!(local.wake.is_some());
        assert!(local.subscriber.is_none());

        let dir = tempfile::tempdir().unwrap();
        let (ca_file, password_file) = write_wake_material(dir.path());
        config.authorization = Some(AuthorizationJournalConfig {
            sentinel_san: "sentinel-projection".into(),
            manifesto_san: Some("manifesto-authz".into()),
            wake: Some(WakeRedisConfig {
                redis_url: "rediss://127.0.0.1:6379".into(),
                username: "authz-hive".into(),
                password_file: password_file.clone(),
                ca_file: ca_file.clone(),
                channel: "authz:v1:wake:hive".into(),
            }),
        });
        let live = setup_authorization(&config, db.clone(), raw.clone(), &policy).unwrap();
        assert!(live.private_routes.is_some());
        assert!(live.wake.is_some());
        assert!(live.subscriber.is_some());

        config.authorization.as_mut().unwrap().wake = Some(WakeRedisConfig {
            redis_url: "redis://127.0.0.1:6379".into(),
            username: "authz-hive".into(),
            password_file,
            ca_file,
            channel: "authz:v1:wake:hive".into(),
        });
        assert!(setup_authorization(&config, db, raw, &policy).is_err());
    }
}
