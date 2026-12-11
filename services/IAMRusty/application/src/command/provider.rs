use crate::usecase::provider::{ProviderError, ProviderTokenResponse, ProviderUseCase};
use async_trait::async_trait;
use iam_domain::entity::provider::Provider;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::sync::Arc;
use uuid::Uuid;

/// Error codes for provider token operations
#[derive(Debug, Clone)]
pub enum ProviderErrorCode {
    UserNotFound,
    ProviderNotSupported,
    NoTokenForProvider,
    AuthenticationFailed,
    DatabaseError,
    ValidationFailed,
}

impl ProviderErrorCode {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::UserNotFound => "user_not_found",
            Self::ProviderNotSupported => "provider_not_supported",
            Self::NoTokenForProvider => "no_token_for_provider",
            Self::AuthenticationFailed => "authentication_failed",
            Self::DatabaseError => "database_error",
            Self::ValidationFailed => "validation_failed",
        }
    }
}

/// Error mapper for provider token commands
pub struct ProviderErrorMapper;

impl CommandErrorMapper for ProviderErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        error.downcast_ref::<ProviderError>().map_or_else(
            || {
                CommandError::infrastructure(
                    ProviderErrorCode::DatabaseError.as_str(),
                    error.to_string(),
                )
            },
            |provider_error| match provider_error {
                ProviderError::UserNotFound => CommandError::authentication(
                    ProviderErrorCode::UserNotFound.as_str(),
                    "Authentication failed",
                ),
                ProviderError::ProviderNotSupported(provider) => CommandError::validation(
                    ProviderErrorCode::ProviderNotSupported.as_str(),
                    format!("Unsupported provider: {provider}"),
                ),
                ProviderError::NoTokenForProvider => CommandError::business(
                    ProviderErrorCode::NoTokenForProvider.as_str(),
                    "No token available for the user and provider",
                ),
                ProviderError::AuthError(msg) => CommandError::authentication(
                    ProviderErrorCode::AuthenticationFailed.as_str(),
                    msg.clone(),
                ),
                ProviderError::DbError(e) => CommandError::infrastructure(
                    ProviderErrorCode::DatabaseError.as_str(),
                    format!("Database error: {e}"),
                ),
            },
        )
    }
}

/// Get provider token command
#[derive(Debug, Clone)]
pub struct GetProviderTokenCommand {
    /// Command instance ID
    pub command_id: Uuid,
    /// User ID to get the token for
    pub user_id: Uuid,
    /// OAuth provider
    pub provider: Provider,
}

impl GetProviderTokenCommand {
    /// Create a new get provider token command
    #[must_use]
    pub fn new(user_id: Uuid, provider: Provider) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            user_id,
            provider,
        }
    }
}

#[async_trait]
impl Command for GetProviderTokenCommand {
    type Result = ProviderTokenResponse;

    fn command_type(&self) -> &'static str {
        "get_provider_token"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        // Validate user_id is not nil
        if self.user_id.is_nil() {
            return Err(CommandError::validation(
                ProviderErrorCode::ValidationFailed.as_str(),
                "User ID cannot be nil",
            ));
        }
        Ok(())
    }
}

/// Get provider token command handler
pub struct GetProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + ?Sized,
{
    provider_use_case: Arc<P>,
}

impl<P> GetProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + ?Sized,
{
    /// Create a new get provider token command handler
    pub const fn new(provider_use_case: Arc<P>) -> Self {
        Self { provider_use_case }
    }
}

#[async_trait]
impl<P> CommandHandler<GetProviderTokenCommand> for GetProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + Send + Sync + ?Sized,
{
    async fn handle(
        &self,
        command: GetProviderTokenCommand,
    ) -> Result<ProviderTokenResponse, CommandError> {
        self.provider_use_case
            .get_provider_token(command.user_id, command.provider)
            .await
            .map_err(|e| ProviderErrorMapper.map_error(Box::new(e)))
    }
}

/// Revoke provider token command
#[derive(Debug, Clone)]
pub struct RevokeProviderTokenCommand {
    /// Command instance ID
    pub command_id: Uuid,
    /// User ID to revoke the token for
    pub user_id: Uuid,
    /// OAuth provider
    pub provider: Provider,
}

impl RevokeProviderTokenCommand {
    /// Create a new revoke provider token command
    #[must_use]
    pub fn new(user_id: Uuid, provider: Provider) -> Self {
        Self {
            command_id: Uuid::new_v4(),
            user_id,
            provider,
        }
    }
}

#[async_trait]
impl Command for RevokeProviderTokenCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "revoke_provider_token"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        // Validate user_id is not nil
        if self.user_id.is_nil() {
            return Err(CommandError::validation(
                ProviderErrorCode::ValidationFailed.as_str(),
                "User ID cannot be nil",
            ));
        }
        Ok(())
    }
}

/// Revoke provider token command handler
pub struct RevokeProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + ?Sized,
{
    provider_use_case: Arc<P>,
}

impl<P> RevokeProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + ?Sized,
{
    /// Create a new revoke provider token command handler
    pub const fn new(provider_use_case: Arc<P>) -> Self {
        Self { provider_use_case }
    }
}

#[async_trait]
impl<P> CommandHandler<RevokeProviderTokenCommand> for RevokeProviderTokenCommandHandler<P>
where
    P: ProviderUseCase + Send + Sync + ?Sized,
{
    async fn handle(&self, command: RevokeProviderTokenCommand) -> Result<(), CommandError> {
        self.provider_use_case
            .revoke_provider_token(command.user_id, command.provider)
            .await
            .map_err(|e| ProviderErrorMapper.map_error(Box::new(e)))
    }
}
