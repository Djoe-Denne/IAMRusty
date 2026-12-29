use std::sync::Arc;

use super::account_lifecycle::{
    AcceptProjectSuccessionTransferCommand, AssessProjectResponsibilitiesCommand,
    BulkProjectSuccessionTransferCommand, BulkUnarchiveOrgProjectsCommand,
    CancelProjectSuccessionTransferCommand, CreateProjectContributionCommand,
    CreateProjectSuccessionTransferCommand, DeclineProjectSuccessionTransferCommand,
    IncorporateProjectContributionCommand, ListArchivedOrgProjectsCommand,
    ListIncomingProjectTransfersCommand, ListProjectContributionsCommand,
    ProjectLifecycleCommandHandler, ProjectLifecycleErrorMapper, UnarchiveProjectCommand,
};
use super::materials::{MaterialCommand, MaterialHandler};
use rustycog::command::{CommandRegistry, CommandRegistryBuilder, RegistryConfig};
use rustycog::config::CommandConfig;

use super::{
    // Component commands
    AddComponentCommand,
    AddComponentCommandHandler,
    // Member commands
    AddMemberCommand,
    AddMemberCommandHandler,
    // Project commands
    ArchiveProjectCommand,
    ArchiveProjectCommandHandler,
    ComponentErrorMapper,
    CreateProjectCommand,
    CreateProjectCommandHandler,
    DeleteProjectCommand,
    DeleteProjectCommandHandler,
    GetBindingGrantSnapshotCommand,
    GetBindingGrantSnapshotCommandHandler,
    GetComponentCommand,
    GetComponentCommandHandler,
    GetMemberCommand,
    GetMemberCommandHandler,
    GetProjectCommand,
    GetProjectCommandHandler,
    GetProjectDetailCommand,
    GetProjectDetailCommandHandler,
    GrantPermissionCommand,
    GrantPermissionCommandHandler,
    JoinProjectCommand,
    JoinProjectCommandHandler,
    ListComponentsCommand,
    ListComponentsCommandHandler,
    ListMembersCommand,
    ListMembersCommandHandler,
    ListProjectsCommand,
    ListProjectsCommandHandler,
    MemberErrorMapper,
    ProjectErrorMapper,
    PublishProjectCommand,
    PublishProjectCommandHandler,
    RemoveComponentCommand,
    RemoveComponentCommandHandler,
    RemoveMemberCommand,
    RemoveMemberCommandHandler,
    ResumeProjectCommand,
    ResumeProjectCommandHandler,
    RevokePermissionCommand,
    RevokePermissionCommandHandler,
    SuspendProjectCommand,
    SuspendProjectCommandHandler,
    TransferOwnershipCommand,
    TransferOwnershipCommandHandler,
    UpdateComponentStatusCommand,
    UpdateComponentStatusCommandHandler,
    UpdateMemberCommand,
    UpdateMemberCommandHandler,
    UpdateProjectCommand,
    UpdateProjectCommandHandler,
    UpsertBindingConsentCommand,
    UpsertBindingConsentCommandHandler,
};
use crate::usecase::{ComponentUseCase, MemberUseCase, ProjectUseCase};

/// Builds the Manifesto command registry from application use cases.
pub struct ManifestoCommandRegistryFactory;

impl ManifestoCommandRegistryFactory {
    /// Create a complete command registry with all Manifesto command handlers.
    pub fn create_manifesto_registry(
        project_usecase: Arc<dyn ProjectUseCase>,
        component_usecase: Arc<dyn ComponentUseCase>,
        member_usecase: Arc<dyn MemberUseCase>,
        command_config: &CommandConfig,
    ) -> CommandRegistry {
        Self::create_manifesto_registry_with_runtime(
            project_usecase,
            component_usecase,
            member_usecase,
            command_config,
            None,
        )
    }

    /// Explicit runtime wiring. None leaves control commands unregistered, never
    /// substitutes a local/digest dispatcher or an in-memory authority.
    pub fn create_manifesto_registry_with_runtime(
        project_usecase: Arc<dyn ProjectUseCase>,
        component_usecase: Arc<dyn ComponentUseCase>,
        member_usecase: Arc<dyn MemberUseCase>,
        command_config: &CommandConfig,
        runtime_control: Option<Arc<dyn apparatus_contracts::runtime::RuntimeControlPort>>,
    ) -> CommandRegistry {
        Self::create_manifesto_registry_full(
            project_usecase,
            component_usecase,
            member_usecase,
            command_config,
            runtime_control,
            None,
        )
    }

    /// Full registry wiring including optional runtime control and project lifecycle use cases.
    pub fn create_manifesto_registry_full(
        project_usecase: Arc<dyn ProjectUseCase>,
        component_usecase: Arc<dyn ComponentUseCase>,
        member_usecase: Arc<dyn MemberUseCase>,
        command_config: &CommandConfig,
        runtime_control: Option<Arc<dyn apparatus_contracts::runtime::RuntimeControlPort>>,
        project_lifecycle: Option<Arc<crate::usecase::account_lifecycle::ProjectLifecycleUseCase>>,
    ) -> CommandRegistry {
        let mut builder = CommandRegistryBuilder::with_config(RegistryConfig::from_retry_config(
            &command_config.retry,
        ));

        // Register project command handlers
        builder = Self::register_project_handlers(builder, project_usecase);

        // Register component command handlers
        builder = Self::register_component_handlers(builder, component_usecase);

        // Register member command handlers
        builder = Self::register_member_handlers(builder, member_usecase);

        if let Some(lifecycle) = project_lifecycle {
            builder = Self::register_lifecycle_handlers(builder, lifecycle);
        }

        if let Some(control) = runtime_control {
            let usecase = Arc::new(crate::usecase::RuntimeControlUseCase::new(control));
            builder = builder.register::<super::RuntimeControlCommand, _>(
                "apparatus_runtime_control_v1".to_owned(),
                Arc::new(super::RuntimeControlCommandHandler::new(usecase)),
                Arc::new(super::RuntimeControlCommandErrorMapper),
            );
        }

        builder.build()
    }

    fn register_lifecycle_handlers(
        builder: CommandRegistryBuilder,
        usecase: Arc<crate::usecase::account_lifecycle::ProjectLifecycleUseCase>,
    ) -> CommandRegistryBuilder {
        let handler = Arc::new(ProjectLifecycleCommandHandler::new(usecase));
        let mapper = Arc::new(ProjectLifecycleErrorMapper);
        builder
            .register::<AssessProjectResponsibilitiesCommand, _>(
                AssessProjectResponsibilitiesCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ListIncomingProjectTransfersCommand, _>(
                ListIncomingProjectTransfersCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<CreateProjectSuccessionTransferCommand, _>(
                CreateProjectSuccessionTransferCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<BulkProjectSuccessionTransferCommand, _>(
                BulkProjectSuccessionTransferCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<CancelProjectSuccessionTransferCommand, _>(
                CancelProjectSuccessionTransferCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<AcceptProjectSuccessionTransferCommand, _>(
                AcceptProjectSuccessionTransferCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<DeclineProjectSuccessionTransferCommand, _>(
                DeclineProjectSuccessionTransferCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ListArchivedOrgProjectsCommand, _>(
                ListArchivedOrgProjectsCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<UnarchiveProjectCommand, _>(
                UnarchiveProjectCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<BulkUnarchiveOrgProjectsCommand, _>(
                BulkUnarchiveOrgProjectsCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<ListProjectContributionsCommand, _>(
                ListProjectContributionsCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<CreateProjectContributionCommand, _>(
                CreateProjectContributionCommand::KEY.to_owned(),
                handler.clone(),
                mapper.clone(),
            )
            .register::<IncorporateProjectContributionCommand, _>(
                IncorporateProjectContributionCommand::KEY.to_owned(),
                handler,
                mapper,
            )
    }

    fn register_project_handlers(
        builder: CommandRegistryBuilder,
        project_usecase: Arc<dyn ProjectUseCase>,
    ) -> CommandRegistryBuilder {
        let create_handler = Arc::new(CreateProjectCommandHandler::new(project_usecase.clone()));
        let materials = Arc::new(MaterialHandler(project_usecase.clone()));
        let get_handler = Arc::new(GetProjectCommandHandler::new(project_usecase.clone()));
        let get_detail_handler =
            Arc::new(GetProjectDetailCommandHandler::new(project_usecase.clone()));
        let update_handler = Arc::new(UpdateProjectCommandHandler::new(project_usecase.clone()));
        let delete_handler = Arc::new(DeleteProjectCommandHandler::new(project_usecase.clone()));
        let list_handler = Arc::new(ListProjectsCommandHandler::new(project_usecase.clone()));
        let publish_handler = Arc::new(PublishProjectCommandHandler::new(project_usecase.clone()));
        let archive_handler = Arc::new(ArchiveProjectCommandHandler::new(project_usecase.clone()));
        let suspend_handler = Arc::new(SuspendProjectCommandHandler::new(project_usecase.clone()));
        let resume_handler = Arc::new(ResumeProjectCommandHandler::new(project_usecase));
        let error_mapper = Arc::new(ProjectErrorMapper);

        builder
            .register::<MaterialCommand, _>(
                MaterialCommand::KEY.to_owned(),
                materials,
                error_mapper.clone(),
            )
            .register::<CreateProjectCommand, _>(
                "create_project".to_string(),
                create_handler,
                error_mapper.clone(),
            )
            .register::<GetProjectCommand, _>(
                "get_project".to_string(),
                get_handler,
                error_mapper.clone(),
            )
            .register::<GetProjectDetailCommand, _>(
                "get_project_detail".to_string(),
                get_detail_handler,
                error_mapper.clone(),
            )
            .register::<UpdateProjectCommand, _>(
                "update_project".to_string(),
                update_handler,
                error_mapper.clone(),
            )
            .register::<DeleteProjectCommand, _>(
                "delete_project".to_string(),
                delete_handler,
                error_mapper.clone(),
            )
            .register::<ListProjectsCommand, _>(
                "list_projects".to_string(),
                list_handler,
                error_mapper.clone(),
            )
            .register::<PublishProjectCommand, _>(
                "publish_project".to_string(),
                publish_handler,
                error_mapper.clone(),
            )
            .register::<ArchiveProjectCommand, _>(
                "archive_project".to_string(),
                archive_handler,
                error_mapper.clone(),
            )
            .register::<SuspendProjectCommand, _>(
                "suspend_project".to_string(),
                suspend_handler,
                error_mapper.clone(),
            )
            .register::<ResumeProjectCommand, _>(
                "resume_project".to_string(),
                resume_handler,
                error_mapper,
            )
    }

    fn register_component_handlers(
        builder: CommandRegistryBuilder,
        component_usecase: Arc<dyn ComponentUseCase>,
    ) -> CommandRegistryBuilder {
        let add_handler = Arc::new(AddComponentCommandHandler::new(component_usecase.clone()));
        let get_handler = Arc::new(GetComponentCommandHandler::new(component_usecase.clone()));
        let list_handler = Arc::new(ListComponentsCommandHandler::new(component_usecase.clone()));
        let update_status_handler = Arc::new(UpdateComponentStatusCommandHandler::new(
            component_usecase.clone(),
        ));
        let snapshot_handler = Arc::new(GetBindingGrantSnapshotCommandHandler::new(
            component_usecase.clone(),
        ));
        let consent_handler = Arc::new(UpsertBindingConsentCommandHandler::new(
            component_usecase.clone(),
        ));
        let remove_handler = Arc::new(RemoveComponentCommandHandler::new(component_usecase));
        let error_mapper = Arc::new(ComponentErrorMapper);

        builder
            .register::<AddComponentCommand, _>(
                "add_component".to_string(),
                add_handler,
                error_mapper.clone(),
            )
            .register::<GetComponentCommand, _>(
                "get_component".to_string(),
                get_handler,
                error_mapper.clone(),
            )
            .register::<ListComponentsCommand, _>(
                "list_components".to_string(),
                list_handler,
                error_mapper.clone(),
            )
            .register::<UpdateComponentStatusCommand, _>(
                "update_component_status".to_string(),
                update_status_handler,
                error_mapper.clone(),
            )
            .register::<GetBindingGrantSnapshotCommand, _>(
                "get_binding_grant_snapshot".to_string(),
                snapshot_handler,
                error_mapper.clone(),
            )
            .register::<UpsertBindingConsentCommand, _>(
                "upsert_binding_consent".to_string(),
                consent_handler,
                error_mapper.clone(),
            )
            .register::<RemoveComponentCommand, _>(
                "remove_component".to_string(),
                remove_handler,
                error_mapper,
            )
    }

    fn register_member_handlers(
        builder: CommandRegistryBuilder,
        member_usecase: Arc<dyn MemberUseCase>,
    ) -> CommandRegistryBuilder {
        let add_handler = Arc::new(AddMemberCommandHandler::new(member_usecase.clone()));
        let join_handler = Arc::new(JoinProjectCommandHandler::new(member_usecase.clone()));
        let get_handler = Arc::new(GetMemberCommandHandler::new(member_usecase.clone()));
        let list_handler = Arc::new(ListMembersCommandHandler::new(member_usecase.clone()));
        let update_handler = Arc::new(UpdateMemberCommandHandler::new(member_usecase.clone()));
        let remove_handler = Arc::new(RemoveMemberCommandHandler::new(member_usecase.clone()));
        let grant_permission_handler =
            Arc::new(GrantPermissionCommandHandler::new(member_usecase.clone()));
        let revoke_permission_handler =
            Arc::new(RevokePermissionCommandHandler::new(member_usecase.clone()));
        let transfer_handler = Arc::new(TransferOwnershipCommandHandler::new(member_usecase));
        let error_mapper = Arc::new(MemberErrorMapper);

        builder
            .register::<AddMemberCommand, _>(
                "add_member".to_string(),
                add_handler,
                error_mapper.clone(),
            )
            .register::<JoinProjectCommand, _>(
                "join_project".to_string(),
                join_handler,
                error_mapper.clone(),
            )
            .register::<GetMemberCommand, _>(
                "get_member".to_string(),
                get_handler,
                error_mapper.clone(),
            )
            .register::<ListMembersCommand, _>(
                "list_members".to_string(),
                list_handler,
                error_mapper.clone(),
            )
            .register::<UpdateMemberCommand, _>(
                "update_member".to_string(),
                update_handler,
                error_mapper.clone(),
            )
            .register::<RemoveMemberCommand, _>(
                "remove_member".to_string(),
                remove_handler,
                error_mapper.clone(),
            )
            .register::<GrantPermissionCommand, _>(
                "grant_permission".to_string(),
                grant_permission_handler,
                error_mapper.clone(),
            )
            .register::<RevokePermissionCommand, _>(
                "revoke_permission".to_string(),
                revoke_permission_handler,
                error_mapper.clone(),
            )
            .register::<TransferOwnershipCommand, _>(
                "transfer_ownership".to_string(),
                transfer_handler,
                error_mapper,
            )
    }
}
