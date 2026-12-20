use async_trait::async_trait;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use rustycog::permission::PrincipalRef;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    dto::{
        CreateProjectRequest, PaginationRequest, ProjectDetailResponse, ProjectListResponse,
        ProjectResponse, UpdateProjectRequest,
    },
    usecase::ProjectUseCase,
    ApplicationError,
};
use manifesto_domain::value_objects::{OwnerType, ProjectStatus};

// =============================================================================
// Error Mapper
// =============================================================================

/// Maps [`ApplicationError`] values produced by project commands.
pub struct ProjectErrorMapper;

impl CommandErrorMapper for ProjectErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        match error.downcast::<ApplicationError>() {
            Ok(app_error) => CommandError::from(*app_error),
            Err(error) => CommandError::business("unknown_error", error.to_string()),
        }
    }
}

// =============================================================================
// Create Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct CreateProjectCommand {
    pub command_id: Uuid,
    pub request: CreateProjectRequest,
    pub actor: PrincipalRef,
}

impl CreateProjectCommand {
    #[must_use]
    pub fn new(request: CreateProjectRequest, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            request,
            actor,
        }
    }
}

#[async_trait]
impl Command for CreateProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "create_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.request.name.trim().is_empty() {
            return Err(CommandError::validation(
                "empty_name",
                "Project name cannot be empty",
            ));
        }

        Ok(())
    }
}

pub struct CreateProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl CreateProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<CreateProjectCommand> for CreateProjectCommandHandler {
    async fn handle(&self, command: CreateProjectCommand) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .create_project(&command.request, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Get Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct GetProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: Option<PrincipalRef>,
}

impl GetProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: Option<PrincipalRef>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for GetProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "get_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct GetProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl GetProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<GetProjectCommand> for GetProjectCommandHandler {
    async fn handle(&self, command: GetProjectCommand) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .get_project(command.project_id, command.actor.as_ref())
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Get Project Detail Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct GetProjectDetailCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: Option<PrincipalRef>,
}

impl GetProjectDetailCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: Option<PrincipalRef>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for GetProjectDetailCommand {
    type Result = ProjectDetailResponse;

    fn command_type(&self) -> &'static str {
        "get_project_detail"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct GetProjectDetailCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl GetProjectDetailCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<GetProjectDetailCommand> for GetProjectDetailCommandHandler {
    async fn handle(
        &self,
        command: GetProjectDetailCommand,
    ) -> Result<ProjectDetailResponse, CommandError> {
        self.project_usecase
            .get_project_detail(command.project_id, command.actor.as_ref())
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Update Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct UpdateProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub request: UpdateProjectRequest,
    pub actor: PrincipalRef,
}

impl UpdateProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, request: UpdateProjectRequest, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            request,
            actor,
        }
    }
}

#[async_trait]
impl Command for UpdateProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "update_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if let Some(name) = &self.request.name {
            if name.trim().is_empty() {
                return Err(CommandError::validation(
                    "empty_name",
                    "Project name cannot be empty",
                ));
            }
        }
        Ok(())
    }
}

pub struct UpdateProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl UpdateProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<UpdateProjectCommand> for UpdateProjectCommandHandler {
    async fn handle(&self, command: UpdateProjectCommand) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .update_project(command.project_id, &command.request, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Delete Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct DeleteProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: PrincipalRef,
}

impl DeleteProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for DeleteProjectCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "delete_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct DeleteProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl DeleteProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<DeleteProjectCommand> for DeleteProjectCommandHandler {
    async fn handle(&self, command: DeleteProjectCommand) -> Result<(), CommandError> {
        self.project_usecase
            .delete_project(command.project_id, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// List Projects Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct ListProjectsCommand {
    pub command_id: Uuid,
    pub owner_type: Option<String>,
    pub owner_id: Option<Uuid>,
    pub status: Option<String>,
    pub search: Option<String>,
    pub actor: Option<PrincipalRef>,
    pub pagination: PaginationRequest,
}

impl ListProjectsCommand {
    #[must_use]
    pub fn new(
        owner_type: Option<String>,
        owner_id: Option<Uuid>,
        status: Option<String>,
        search: Option<String>,
        actor: Option<PrincipalRef>,
        pagination: PaginationRequest,
    ) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            owner_type,
            owner_id,
            status,
            search,
            actor,
            pagination,
        }
    }
}

#[async_trait]
impl Command for ListProjectsCommand {
    type Result = ProjectListResponse;

    fn command_type(&self) -> &'static str {
        "list_projects"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ListProjectsCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl ListProjectsCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<ListProjectsCommand> for ListProjectsCommandHandler {
    async fn handle(
        &self,
        command: ListProjectsCommand,
    ) -> Result<ProjectListResponse, CommandError> {
        let owner_type = command
            .owner_type
            .as_ref()
            .map(|s| OwnerType::from_str(s))
            .transpose()
            .map_err(|e| CommandError::validation("invalid_owner_type", e.to_string()))?;

        let status = command
            .status
            .as_ref()
            .map(|s| ProjectStatus::from_str(s))
            .transpose()
            .map_err(|e| CommandError::validation("invalid_status", e.to_string()))?;

        self.project_usecase
            .list_projects(
                owner_type,
                command.owner_id,
                status,
                command.search,
                command.actor.as_ref(),
                &command.pagination,
            )
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Publish Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct PublishProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: PrincipalRef,
}

impl PublishProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for PublishProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "publish_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct PublishProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl PublishProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<PublishProjectCommand> for PublishProjectCommandHandler {
    async fn handle(
        &self,
        command: PublishProjectCommand,
    ) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .publish_project(command.project_id, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Archive Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct ArchiveProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: PrincipalRef,
}

impl ArchiveProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for ArchiveProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "archive_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ArchiveProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl ArchiveProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<ArchiveProjectCommand> for ArchiveProjectCommandHandler {
    async fn handle(
        &self,
        command: ArchiveProjectCommand,
    ) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .archive_project(command.project_id, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Suspend Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct SuspendProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: PrincipalRef,
}

impl SuspendProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for SuspendProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "suspend_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct SuspendProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl SuspendProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<SuspendProjectCommand> for SuspendProjectCommandHandler {
    async fn handle(
        &self,
        command: SuspendProjectCommand,
    ) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .suspend_project(command.project_id, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}

// =============================================================================
// Resume Project Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct ResumeProjectCommand {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub actor: PrincipalRef,
}

impl ResumeProjectCommand {
    #[must_use]
    pub fn new(project_id: Uuid, actor: PrincipalRef) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            project_id,
            actor,
        }
    }
}

#[async_trait]
impl Command for ResumeProjectCommand {
    type Result = ProjectResponse;

    fn command_type(&self) -> &'static str {
        "resume_project"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ResumeProjectCommandHandler {
    project_usecase: Arc<dyn ProjectUseCase>,
}

impl ResumeProjectCommandHandler {
    pub fn new(project_usecase: Arc<dyn ProjectUseCase>) -> Self {
        Self { project_usecase }
    }
}

#[async_trait]
impl CommandHandler<ResumeProjectCommand> for ResumeProjectCommandHandler {
    async fn handle(&self, command: ResumeProjectCommand) -> Result<ProjectResponse, CommandError> {
        self.project_usecase
            .resume_project(command.project_id, &command.actor)
            .await
            .map_err(CommandError::from)
    }
}
