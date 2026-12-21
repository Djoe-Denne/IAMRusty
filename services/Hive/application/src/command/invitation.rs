use async_trait::async_trait;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    dto::{
        CreateInvitationRequest, InvitationDetailsResponse, InvitationListResponse,
        InvitationResponse, PaginationRequest,
    },
    usecase::{invitation::EMAIL_MISMATCH, InvitationUseCase},
    ApplicationError,
};

#[derive(Debug, Clone)]
pub struct CreateInvitationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub request: CreateInvitationRequest,
    pub invited_by_user_id: Uuid,
    pub invited_by_issuer: String,
}

impl CreateInvitationCommand {
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        request: CreateInvitationRequest,
        invited_by_user_id: Uuid,
    ) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            request,
            invited_by_user_id,
            invited_by_issuer: String::new(),
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.invited_by_issuer = issuer.into();
        self
    }
}

#[async_trait]
impl Command for CreateInvitationCommand {
    type Result = InvitationResponse;

    fn command_type(&self) -> &'static str {
        "create_invitation"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct CreateInvitationCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl CreateInvitationCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<CreateInvitationCommand> for CreateInvitationCommandHandler {
    async fn handle(
        &self,
        command: CreateInvitationCommand,
    ) -> Result<InvitationResponse, CommandError> {
        self.invitation_usecase
            .create_invitation(
                command.organization_id,
                &command.request,
                command.invited_by_user_id,
                &command.invited_by_issuer,
            )
            .await
            .map_err(|error| match error {
                crate::ApplicationError::Domain(
                    rustycog::core::error::DomainError::PermissionDenied { .. },
                ) => CommandError::business("PERMISSION_DENIED", "Access forbidden"),
                ApplicationError::Domain(
                    rustycog::core::error::DomainError::ExternalServiceError { .. },
                ) => CommandError::business("invitation_unavailable", "Invitation unavailable"),
                other => CommandError::business("create_invitation_failed", other.to_string()),
            })
    }
}

// List Invitations Command
#[derive(Debug, Clone)]
pub struct ListInvitationsCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub pagination: PaginationRequest,
    pub user_id: Option<Uuid>,
}

impl ListInvitationsCommand {
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        pagination: PaginationRequest,
        user_id: Option<Uuid>,
    ) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            pagination,
            user_id,
        }
    }
}

#[async_trait]
impl Command for ListInvitationsCommand {
    type Result = InvitationListResponse;

    fn command_type(&self) -> &'static str {
        "list_invitations"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ListInvitationsCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl ListInvitationsCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<ListInvitationsCommand> for ListInvitationsCommandHandler {
    async fn handle(
        &self,
        _command: ListInvitationsCommand,
    ) -> Result<InvitationListResponse, CommandError> {
        let _ = &self.invitation_usecase;
        // TODO: Implement list_invitations in InvitationUseCase
        Err(CommandError::business(
            "list_invitations_not_implemented",
            "List invitations functionality not yet implemented",
        ))
    }
}

// Cancel Invitation Command
#[derive(Debug, Clone)]
pub struct CancelInvitationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub invitation_id: Uuid,
    pub user_id: Option<Uuid>,
    pub issuer: String,
}

impl CancelInvitationCommand {
    #[must_use]
    pub fn new(organization_id: Uuid, invitation_id: Uuid, user_id: Option<Uuid>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            invitation_id,
            user_id,
            issuer: String::new(),
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = issuer.into();
        self
    }
}

#[async_trait]
impl Command for CancelInvitationCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "cancel_invitation"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct CancelInvitationCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl CancelInvitationCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<CancelInvitationCommand> for CancelInvitationCommandHandler {
    async fn handle(&self, command: CancelInvitationCommand) -> Result<(), CommandError> {
        self.invitation_usecase
            .cancel_invitation(
                command.organization_id,
                command.invitation_id,
                command.user_id,
                &command.issuer,
            )
            .await
            .map_err(|error| match error {
                crate::ApplicationError::Domain(
                    rustycog::core::error::DomainError::EntityNotFound { .. },
                ) => CommandError::business("invitation_not_found", "Invitation not found"),
                crate::ApplicationError::Domain(
                    rustycog::core::error::DomainError::PermissionDenied { .. },
                ) => CommandError::business("PERMISSION_DENIED", "Access forbidden"),
                error => CommandError::business("cancel_invitation_failed", error.to_string()),
            })
    }
}

// Accept Invitation Command
#[derive(Clone)]
pub struct AcceptInvitationCommand {
    pub command_id: Uuid,
    pub token: String,
    pub user_id: Uuid,
    pub issuer: String,
}

impl std::fmt::Debug for AcceptInvitationCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcceptInvitationCommand")
            .field("command_id", &self.command_id)
            .finish_non_exhaustive()
    }
}

impl AcceptInvitationCommand {
    #[must_use]
    pub fn new(token: String, user_id: Uuid, issuer: impl Into<String>) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            token,
            user_id,
            issuer: issuer.into(),
        }
    }
}

#[async_trait]
impl Command for AcceptInvitationCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "accept_invitation"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        let trimmed = self.token.trim();
        if trimmed.is_empty() {
            return Err(CommandError::validation(
                "empty_token",
                "Invitation token cannot be empty",
            ));
        }
        if self.token.len() > 128 || !self.token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(CommandError::validation(
                "invalid_token",
                "Invitation token format is invalid",
            ));
        }
        Ok(())
    }
}

pub struct AcceptInvitationCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl AcceptInvitationCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<AcceptInvitationCommand> for AcceptInvitationCommandHandler {
    async fn handle(&self, command: AcceptInvitationCommand) -> Result<(), CommandError> {
        self.invitation_usecase
            .accept_invitation(command.token, command.user_id, &command.issuer)
            .await
            .map_err(|error| match error {
                crate::ApplicationError::OrganizationAdmission(refusal) => refusal.into(),
                crate::ApplicationError::Domain(
                    rustycog::core::error::DomainError::PermissionDenied { .. },
                ) => CommandError::business("PERMISSION_DENIED", "Access forbidden"),
                ApplicationError::Domain(rustycog::core::error::DomainError::EntityNotFound {
                    ..
                }) => CommandError::business("invitation_not_found", "Invitation unavailable"),
                ApplicationError::ValidationError(errors)
                    if errors
                        .iter()
                        .any(|issue| issue.code.as_deref() == Some(EMAIL_MISMATCH)) =>
                {
                    CommandError::business(EMAIL_MISMATCH, "Address verification required")
                }
                ApplicationError::ExternalService { .. } => {
                    CommandError::business("invitation_unavailable", "Invitation unavailable")
                }
                _ => CommandError::business("accept_invitation_failed", "Invitation unavailable"),
            })
    }
}

// Get Invitation By Token Command
#[derive(Clone)]
pub struct GetInvitationByTokenCommand {
    pub command_id: Uuid,
    pub token: String,
}

impl std::fmt::Debug for GetInvitationByTokenCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GetInvitationByTokenCommand")
            .field("command_id", &self.command_id)
            .finish_non_exhaustive()
    }
}

impl GetInvitationByTokenCommand {
    #[must_use]
    pub fn new(token: String) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            token,
        }
    }
}

#[async_trait]
impl Command for GetInvitationByTokenCommand {
    type Result = InvitationDetailsResponse;

    fn command_type(&self) -> &'static str {
        "get_invitation_by_token"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        let trimmed = self.token.trim();
        if trimmed.is_empty() {
            return Err(CommandError::validation(
                "empty_token",
                "Invitation token cannot be empty",
            ));
        }
        if self.token.len() > 128 || !self.token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(CommandError::validation(
                "invalid_token",
                "Invitation token format is invalid",
            ));
        }
        Ok(())
    }
}

pub struct GetInvitationByTokenCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl GetInvitationByTokenCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<GetInvitationByTokenCommand> for GetInvitationByTokenCommandHandler {
    async fn handle(
        &self,
        _command: GetInvitationByTokenCommand,
    ) -> Result<InvitationDetailsResponse, CommandError> {
        let _ = &self.invitation_usecase;
        // TODO: Implement get_invitation_by_token in InvitationUseCase
        Err(CommandError::business(
            "get_invitation_by_token_not_implemented",
            "Get invitation by token functionality not yet implemented",
        ))
    }
}

// Resend Invitation Command
#[derive(Debug, Clone)]
pub struct ResendInvitationCommand {
    pub command_id: Uuid,
    pub organization_id: Uuid,
    pub invitation_id: Uuid,
}

impl ResendInvitationCommand {
    #[must_use]
    pub fn new(organization_id: Uuid, invitation_id: Uuid) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            organization_id,
            invitation_id,
        }
    }
}

#[async_trait]
impl Command for ResendInvitationCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "resend_invitation"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

pub struct ResendInvitationCommandHandler {
    invitation_usecase: Arc<dyn InvitationUseCase>,
}

impl ResendInvitationCommandHandler {
    pub fn new(invitation_usecase: Arc<dyn InvitationUseCase>) -> Self {
        Self { invitation_usecase }
    }
}

#[async_trait]
impl CommandHandler<ResendInvitationCommand> for ResendInvitationCommandHandler {
    async fn handle(&self, _command: ResendInvitationCommand) -> Result<(), CommandError> {
        let _ = &self.invitation_usecase;
        // TODO: Implement resend_invitation in InvitationUseCase
        Err(CommandError::business(
            "resend_invitation_not_implemented",
            "Resend invitation functionality not yet implemented",
        ))
    }
}

pub struct InvitationErrorMapper;

impl CommandErrorMapper for InvitationErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        error.downcast_ref::<ApplicationError>().map_or_else(
            || CommandError::infrastructure("unknown_error", error.to_string()),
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use rustycog::{
        command::{Command, CommandError, CommandHandler},
        core::error::DomainError,
    };
    use uuid::Uuid;

    use super::{AcceptInvitationCommand, AcceptInvitationCommandHandler};
    use crate::{
        dto::invitation::{CreateInvitationRequest, InvitationResponse},
        usecase::invitation::InvitationUseCase,
        ApplicationError,
    };

    struct StubInvitationUseCase(Result<(), ApplicationError>);

    #[async_trait]
    impl InvitationUseCase for StubInvitationUseCase {
        async fn create_invitation(
            &self,
            _: Uuid,
            _: &CreateInvitationRequest,
            _: Uuid,
            _: &str,
        ) -> Result<InvitationResponse, ApplicationError> {
            unreachable!()
        }
        async fn accept_invitation(
            &self,
            _: String,
            _: Uuid,
            _: &str,
        ) -> Result<(), ApplicationError> {
            match &self.0 {
                Ok(()) => Ok(()),
                Err(ApplicationError::Domain(DomainError::PermissionDenied { message })) => Err(
                    ApplicationError::Domain(DomainError::permission_denied(message)),
                ),
                Err(ApplicationError::Domain(DomainError::BusinessRuleViolation { rule })) => Err(
                    ApplicationError::Domain(DomainError::business_rule_violation(rule)),
                ),
                Err(other) => Err(ApplicationError::internal_error(&other.to_string())),
            }
        }
        async fn cancel_invitation(
            &self,
            _: Uuid,
            _: Uuid,
            _: Option<Uuid>,
            _: &str,
        ) -> Result<(), ApplicationError> {
            unreachable!()
        }
        async fn get_invitation(&self, _: Uuid) -> Result<InvitationResponse, ApplicationError> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn accept_invitation_preserves_permission_denied_and_validates_token_bounds() {
        assert!(
            AcceptInvitationCommand::new(String::new(), Uuid::new_v4(), "iss")
                .validate()
                .is_err()
        );
        assert!(
            AcceptInvitationCommand::new("bad\ntoken".into(), Uuid::new_v4(), "iss")
                .validate()
                .is_err()
        );
        assert!(
            AcceptInvitationCommand::new("a".repeat(129), Uuid::new_v4(), "iss")
                .validate()
                .is_err()
        );
        assert!(
            AcceptInvitationCommand::new("valid-64-hex-token".into(), Uuid::new_v4(), "iss")
                .validate()
                .is_ok()
        );

        let denied_handler = AcceptInvitationCommandHandler::new(Arc::new(StubInvitationUseCase(
            Err(ApplicationError::Domain(DomainError::permission_denied(
                "Organization access unavailable",
            ))),
        )));
        let denied = denied_handler
            .handle(AcceptInvitationCommand::new(
                "tok".into(),
                Uuid::new_v4(),
                "https://platform.example/iam",
            ))
            .await
            .unwrap_err();
        assert!(matches!(
            denied,
            CommandError::Business { ref code, .. } if code == "PERMISSION_DENIED"
        ));

        let rule_handler = AcceptInvitationCommandHandler::new(Arc::new(StubInvitationUseCase(
            Err(ApplicationError::Domain(
                DomainError::business_rule_violation("Invitation is bound to a different user"),
            )),
        )));
        let rule = rule_handler
            .handle(AcceptInvitationCommand::new(
                "tok".into(),
                Uuid::new_v4(),
                "https://platform.example/iam",
            ))
            .await
            .unwrap_err();
        assert!(matches!(
            rule,
            CommandError::Business { ref code, .. } if code == "accept_invitation_failed"
        ));
    }
}
