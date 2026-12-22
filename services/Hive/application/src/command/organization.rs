use async_trait::async_trait;
use rustycog::{
    command::{Command, CommandError, CommandErrorMapper, CommandHandler},
    core::error::DomainError,
};
use std::sync::Arc;
use uuid::Uuid;
use validator::Validate;

use crate::{
    dto::{
        CreateOrganizationRequest, OrganizationListResponse, OrganizationResponse,
        OrganizationSearchRequest, PaginationRequest, UpdateOrganizationRequest,
    },
    usecase::OrganizationUseCase,
    ApplicationError,
};

// =============================================================================
// Create Organization Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct CreateOrganizationCommand {
    pub command_id: Uuid,
    pub request: CreateOrganizationRequest,
    pub user_id: Uuid,
    pub issuer: String,
}

impl CreateOrganizationCommand {
    #[must_use]
    pub fn new(
        request: CreateOrganizationRequest,
        user_id: Uuid,
        issuer: impl Into<String>,
    ) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            request,
            user_id,
            issuer: issuer.into(),
        }
    }
}

#[async_trait]
impl Command for CreateOrganizationCommand {
    type Result = OrganizationResponse;

    fn command_type(&self) -> &'static str {
        "create_organization"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.request.protection.intent.is_nil()
            || self.request.description.is_some()
            || self.request.avatar_url.is_some()
        {
            return Err(CommandError::validation(
                "creation_scope",
                "Supply a fresh protection intent and public directory fields only",
            ));
        }
        if self.request.name.trim().is_empty() {
            return Err(CommandError::validation(
                "empty_name",
                "Organization name cannot be empty",
            ));
        }

        if self.request.slug.trim().is_empty() {
            return Err(CommandError::validation(
                "empty_slug",
                "Organization slug cannot be empty",
            ));
        }

        Ok(())
    }
}

pub struct CreateOrganizationCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl CreateOrganizationCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<CreateOrganizationCommand> for CreateOrganizationCommandHandler {
    async fn handle(
        &self,
        command: CreateOrganizationCommand,
    ) -> Result<OrganizationResponse, CommandError> {
        self.organization_usecase
            .create_organization(&command.request, command.user_id, &command.issuer)
            .await
            .map_err(|error| match error {
                ApplicationError::Domain(DomainError::BusinessRuleViolation { rule })
                    if rule == "CREATION_INTENT_CONFLICT" =>
                {
                    CommandError::business("creation_conflict", "Creation intent already used")
                }
                ApplicationError::Internal { .. } => CommandError::infrastructure(
                    "creation_unavailable",
                    "Creation writer unavailable",
                ),
                _ => CommandError::business("create_failed", "Organization creation refused"),
            })
    }
}

// =============================================================================
// Get Organization Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct GetOrganizationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub user_id: Option<Uuid>,
}

impl GetOrganizationCommand {
    #[must_use]
    pub fn new(organization_id: Uuid, user_id: Option<Uuid>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            user_id,
        }
    }
}

#[async_trait]
impl Command for GetOrganizationCommand {
    type Result = OrganizationResponse;

    fn command_type(&self) -> &'static str {
        "get_organization"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        // Organization ID is already validated by UUID type
        Ok(())
    }
}

pub struct GetOrganizationCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl GetOrganizationCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<GetOrganizationCommand> for GetOrganizationCommandHandler {
    async fn handle(
        &self,
        command: GetOrganizationCommand,
    ) -> Result<OrganizationResponse, CommandError> {
        self.organization_usecase
            .get_organization(command.organization_id, command.user_id)
            .await
            .map_err(|e| CommandError::business("get_failed", e.to_string()))
    }
}

// =============================================================================
// Update Organization Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct UpdateOrganizationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub request: UpdateOrganizationRequest,
    pub user_id: Uuid,
    pub issuer: Option<String>,
}

impl UpdateOrganizationCommand {
    #[must_use]
    pub fn new(organization_id: Uuid, request: UpdateOrganizationRequest, user_id: Uuid) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            request,
            user_id,
            issuer: None,
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: String) -> Self {
        self.issuer = Some(issuer);
        self
    }
}

#[async_trait]
impl Command for UpdateOrganizationCommand {
    type Result = OrganizationResponse;

    fn command_type(&self) -> &'static str {
        "update_organization"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.request.description.is_some()
            || self.request.avatar_url.is_some()
            || self.request.settings.is_some()
        {
            return Err(CommandError::validation(
                "protected_fields",
                "Only the public organization label can be updated here",
            ));
        }
        if let Some(ref name) = self.request.name {
            if name.trim().is_empty() {
                return Err(CommandError::validation(
                    "empty_name",
                    "Organization name cannot be empty",
                ));
            }
        }

        Ok(())
    }
}

pub struct UpdateOrganizationCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl UpdateOrganizationCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<UpdateOrganizationCommand> for UpdateOrganizationCommandHandler {
    async fn handle(
        &self,
        command: UpdateOrganizationCommand,
    ) -> Result<OrganizationResponse, CommandError> {
        let issuer = command.issuer.as_deref().ok_or_else(|| {
            CommandError::authentication("PRINCIPAL_REQUIRED", "Principal authority required")
        })?;
        self.organization_usecase
            .update_organization(
                command.organization_id,
                &command.request,
                command.user_id,
                issuer,
            )
            .await
            .map_err(|e| CommandError::business("update_failed", e.to_string()))
    }
}

// =============================================================================
// Delete Organization Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct DeleteOrganizationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub user_id: Uuid,
    pub issuer: Option<String>,
}

impl DeleteOrganizationCommand {
    #[must_use]
    pub fn new(organization_id: Uuid, user_id: Uuid) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            user_id,
            issuer: None,
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: String) -> Self {
        self.issuer = Some(issuer);
        self
    }
}

#[async_trait]
impl Command for DeleteOrganizationCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "delete_organization"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct DeleteOrganizationCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl DeleteOrganizationCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<DeleteOrganizationCommand> for DeleteOrganizationCommandHandler {
    async fn handle(&self, command: DeleteOrganizationCommand) -> Result<(), CommandError> {
        let issuer = command.issuer.as_deref().ok_or_else(|| {
            CommandError::authentication("PRINCIPAL_REQUIRED", "Principal authority required")
        })?;
        self.organization_usecase
            .delete_organization(command.organization_id, command.user_id, issuer)
            .await
            .map_err(|error| {
                use hive_domain::port::repository::directory_enrollment::PENDING_DELETION_RULE;
                match error {
                    ApplicationError::Domain(DomainError::BusinessRuleViolation { rule })
                        if rule == PENDING_DELETION_RULE =>
                    {
                        CommandError::business(
                            PENDING_DELETION_RULE,
                            "Organization cannot be deleted while directory enrollment is pending.",
                        )
                    }
                    other => CommandError::business("delete_failed", other.to_string()),
                }
            })
    }
}

// =============================================================================
// List Organizations Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct ListOrganizationsCommand {
    pub command_id: Uuid,
    pub user_id: Uuid,
    pub issuer: Option<String>,
    pub pagination: PaginationRequest,
}

impl ListOrganizationsCommand {
    #[must_use]
    pub fn new(user_id: Uuid, pagination: PaginationRequest) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            user_id,
            issuer: None,
            pagination,
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: String) -> Self {
        self.issuer = Some(issuer);
        self
    }
}

#[async_trait]
impl Command for ListOrganizationsCommand {
    type Result = OrganizationListResponse;

    fn command_type(&self) -> &'static str {
        "list_organizations"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ListOrganizationsCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl ListOrganizationsCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<ListOrganizationsCommand> for ListOrganizationsCommandHandler {
    async fn handle(
        &self,
        command: ListOrganizationsCommand,
    ) -> Result<OrganizationListResponse, CommandError> {
        let issuer = command.issuer.as_deref().ok_or_else(|| {
            CommandError::authentication("PRINCIPAL_REQUIRED", "Principal authority required")
        })?;
        self.organization_usecase
            .list_organizations(command.user_id, issuer, &command.pagination)
            .await
            .map_err(|e| CommandError::business("list_failed", e.to_string()))
    }
}

// =============================================================================
// Search Organizations Command
// =============================================================================

#[derive(Debug, Clone)]
pub struct SearchOrganizationsCommand {
    pub command_id: Uuid,
    pub request: OrganizationSearchRequest,
    pub user_id: Option<Uuid>,
    pub principal: Option<rustycog::permission::PrincipalRef>,
}

impl SearchOrganizationsCommand {
    #[must_use]
    pub fn new(request: OrganizationSearchRequest, user_id: Option<Uuid>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            request,
            user_id,
            principal: None,
        }
    }

    #[must_use]
    pub fn with_principal(mut self, principal: rustycog::permission::PrincipalRef) -> Self {
        self.user_id = Some(principal.subject);
        self.principal = Some(principal);
        self
    }
}

#[async_trait]
impl Command for SearchOrganizationsCommand {
    type Result = OrganizationListResponse;

    fn command_type(&self) -> &'static str {
        "search_organizations"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        self.request.validate().map_err(|_| {
            CommandError::validation("invalid_search", "Invalid search term or page size")
        })
    }
}

pub struct SearchOrganizationsCommandHandler {
    organization_usecase: Arc<dyn OrganizationUseCase>,
}

impl SearchOrganizationsCommandHandler {
    pub fn new(organization_usecase: Arc<dyn OrganizationUseCase>) -> Self {
        Self {
            organization_usecase,
        }
    }
}

#[async_trait]
impl CommandHandler<SearchOrganizationsCommand> for SearchOrganizationsCommandHandler {
    async fn handle(
        &self,
        command: SearchOrganizationsCommand,
    ) -> Result<OrganizationListResponse, CommandError> {
        if command.user_id.is_some() && command.principal.is_none() {
            return Err(CommandError::authentication(
                "PRINCIPAL_REQUIRED",
                "Principal authority required",
            ));
        }
        self.organization_usecase
            .search_organizations(&command.request, command.principal)
            .await
            .map_err(|e| CommandError::business("search_failed", e.to_string()))
    }
}

// =============================================================================
// Error Mapper
// =============================================================================

pub struct OrganizationErrorMapper;

impl CommandErrorMapper for OrganizationErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        error.downcast_ref::<ApplicationError>().map_or_else(
            || CommandError::business("unknown_error", error.to_string()),
            |error| match error {
                ApplicationError::Domain(domain_error) => {
                    CommandError::business("domain_error", domain_error.to_string())
                }
                ApplicationError::ValidationError(_) => {
                    CommandError::validation("validation_failed", error.to_string())
                }
                ApplicationError::ExternalService { .. } => {
                    CommandError::infrastructure("external_error", error.to_string())
                }
                ApplicationError::OrganizationAdmission(refusal) => (*refusal).into(),
                ApplicationError::RateLimit { .. } => {
                    CommandError::business("rate_limit", error.to_string())
                }
                ApplicationError::Internal { .. } => {
                    CommandError::infrastructure("internal_error", error.to_string())
                }
            },
        )
    }
}
