use crate::usecase::token::{TokenError, TokenUseCase};
use async_trait::async_trait;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

/// Error codes for token-related operations
#[derive(Debug, Clone)]
pub enum TokenErrorCode {
    RepositoryError,
    TokenServiceError,
    TokenNotFound,
    TokenInvalid,
    TokenExpired,
    AuthenticationFailed,
    ValidationFailed,
}

impl TokenErrorCode {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::RepositoryError => "repository_error",
            Self::TokenServiceError => "token_service_error",
            Self::TokenNotFound => "token_not_found",
            Self::TokenInvalid => "token_invalid",
            Self::TokenExpired => "token_expired",
            Self::AuthenticationFailed => "authentication_failed",
            Self::ValidationFailed => "validation_failed",
        }
    }
}

/// Error mapper for token-related commands
pub struct TokenErrorMapper;

impl CommandErrorMapper for TokenErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        error.downcast_ref::<TokenError>().map_or_else(
            || {
                let error_msg = error.to_string();
                if Self::is_authentication_related_error(&error_msg) {
                    CommandError::validation(
                        TokenErrorCode::AuthenticationFailed.as_str(),
                        format!("Authentication failed: {error_msg}"),
                    )
                } else {
                    CommandError::infrastructure(
                        TokenErrorCode::RepositoryError.as_str(),
                        error.to_string(),
                    )
                }
            },
            |token_error| match token_error {
                TokenError::DomainError(domain_error) => {
                    use iam_domain::error::DomainError;
                    match domain_error {
                        DomainError::TokenNotFound => CommandError::authentication(
                            TokenErrorCode::TokenNotFound.as_str(),
                            "Authentication failed: Token not found",
                        ),
                        DomainError::TokenExpired => CommandError::authentication(
                            TokenErrorCode::TokenExpired.as_str(),
                            "Authentication failed: Token expired",
                        ),
                        DomainError::InvalidToken => CommandError::authentication(
                            TokenErrorCode::TokenInvalid.as_str(),
                            "Authentication failed: Invalid token",
                        ),
                        DomainError::TokenValidationFailed(_) => CommandError::authentication(
                            TokenErrorCode::TokenInvalid.as_str(),
                            "Authentication failed: Token validation failed",
                        ),
                        DomainError::RepositoryError(_) => CommandError::infrastructure(
                            TokenErrorCode::RepositoryError.as_str(),
                            "Repository error during token operation",
                        ),
                        _ => CommandError::infrastructure(
                            TokenErrorCode::TokenServiceError.as_str(),
                            "Token service error",
                        ),
                    }
                }
                TokenError::RepositoryError(_) => CommandError::infrastructure(
                    TokenErrorCode::RepositoryError.as_str(),
                    error.to_string(),
                ),
                TokenError::TokenServiceError(inner) => {
                    let error_msg = inner.clone();
                    if Self::is_authentication_related_error(&error_msg) {
                        CommandError::business(
                            TokenErrorCode::AuthenticationFailed.as_str(),
                            format!("Authentication failed: {error_msg}"),
                        )
                    } else {
                        CommandError::infrastructure(
                            TokenErrorCode::TokenServiceError.as_str(),
                            error.to_string(),
                        )
                    }
                }
                TokenError::TokenNotFound => CommandError::authentication(
                    TokenErrorCode::TokenNotFound.as_str(),
                    "Authentication failed: Invalid refresh token",
                ),
                TokenError::TokenInvalid => CommandError::authentication(
                    TokenErrorCode::TokenInvalid.as_str(),
                    "Authentication failed: Invalid refresh token",
                ),
                TokenError::TokenExpired => CommandError::authentication(
                    TokenErrorCode::TokenExpired.as_str(),
                    "Authentication failed: Expired refresh token",
                ),
            },
        )
    }
}

impl TokenErrorMapper {
    fn is_authentication_related_error(error_msg: &str) -> bool {
        error_msg.contains("expired")
            || error_msg.contains("invalid")
            || error_msg.contains("Token expired")
            || error_msg.contains("Invalid token")
            || error_msg.contains("JWT error")
            || error_msg.contains("malformed")
            || error_msg.contains("signature")
    }
}

/// Get JWKS command
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetJwksCommand {
    /// Command instance ID
    pub command_id: Uuid,
}

impl GetJwksCommand {
    /// Create a new get JWKS command
    #[must_use]
    pub fn new() -> Self {
        Self {
            command_id: Uuid::new_v4(),
        }
    }
}

impl Default for GetJwksCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl Command for GetJwksCommand {
    type Result = iam_domain::entity::token::JwkSet;

    fn command_type(&self) -> &'static str {
        "get_jwks"
    }

    fn command_id(&self) -> Uuid {
        self.command_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        // No validation needed for JWKS
        Ok(())
    }
}

/// Get JWKS command handler
pub struct GetJwksCommandHandler<T>
where
    T: TokenUseCase + ?Sized,
{
    token_use_case: Arc<T>,
}

impl<T> GetJwksCommandHandler<T>
where
    T: TokenUseCase + ?Sized,
{
    /// Create a new get JWKS command handler
    pub const fn new(token_use_case: Arc<T>) -> Self {
        Self { token_use_case }
    }
}

#[async_trait]
impl<T> CommandHandler<GetJwksCommand> for GetJwksCommandHandler<T>
where
    T: TokenUseCase + Send + Sync + ?Sized,
{
    async fn handle(
        &self,
        _command: GetJwksCommand,
    ) -> Result<iam_domain::entity::token::JwkSet, CommandError> {
        self.token_use_case
            .get_jwks()
            .await
            .map_err(|e| TokenErrorMapper.map_error(Box::new(e)))
    }
}
