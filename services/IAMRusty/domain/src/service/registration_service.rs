use async_trait::async_trait;
use std::sync::Arc;

use crate::error::DomainError;
use crate::port::{
    repository::{AuthenticationSessionWriter, UserReadRepository},
    service::RegistrationTokenService,
};
use uuid::Uuid;

/// Username check result
#[derive(Debug)]
pub struct UsernameCheckResult {
    pub available: bool,
    pub suggestions: Vec<String>,
}

/// Username validation service
pub struct UsernameValidator;

impl UsernameValidator {
    /// Validate username format.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the username is shorter than 3 characters, longer than 50,
    /// contains characters other than alphanumeric, `_` or `-`, or has no letter.
    pub fn validate(username: &str) -> Result<(), DomainError> {
        if username.len() < 3 {
            return Err(DomainError::InvalidUsername);
        }
        if username.len() > 50 {
            return Err(DomainError::InvalidUsername);
        }
        if !username
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            return Err(DomainError::InvalidUsername);
        }
        // Require at least one letter (cannot be only numbers/symbols)
        if !username.chars().any(char::is_alphabetic) {
            return Err(DomainError::InvalidUsername);
        }
        Ok(())
    }

    /// Generate username suggestions when username is taken
    #[must_use]
    pub fn generate_suggestions(base_username: &str) -> Vec<String> {
        let mut suggestions = Vec::new();

        // Add numeric suffixes
        for _i in 1..=4 {
            // Add timestamp-based suffix (simpler than rand)
            use std::time::{SystemTime, UNIX_EPOCH};
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                % 1000; // Get last 3 digits of milliseconds
            suggestions.push(format!("{base_username}_{timestamp}"));
        }
        suggestions
    }
}

/// Registration service trait
#[async_trait]
pub trait RegistrationService: Send + Sync {
    /// Complete a browser draft and return its user ID without issuing a session.
    async fn complete_registration(
        &self,
        registration_token: &str,
        username: String,
    ) -> Result<Uuid, DomainError>;

    /// Check username availability
    async fn check_username(&self, username: &str) -> Result<UsernameCheckResult, DomainError>;
}

/// Registration service implementation
pub struct RegistrationServiceImpl<UR, RTS> {
    user_read_repo: Arc<UR>,
    registration_token_service: Arc<RTS>,
    session_writer: Arc<dyn AuthenticationSessionWriter>,
}

impl<UR, RTS> RegistrationServiceImpl<UR, RTS> {
    #[must_use]
    pub fn new(
        user_read_repo: Arc<UR>,
        registration_token_service: Arc<RTS>,
        session_writer: Arc<dyn AuthenticationSessionWriter>,
    ) -> Self {
        Self {
            user_read_repo,
            registration_token_service,
            session_writer,
        }
    }
}

#[async_trait]
impl<UR, RTS> RegistrationService for RegistrationServiceImpl<UR, RTS>
where
    UR: UserReadRepository + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    <UR as UserReadRepository>::Error: std::error::Error + Send + Sync + 'static,
{
    async fn complete_registration(
        &self,
        registration_token: &str,
        username: String,
    ) -> Result<Uuid, DomainError> {
        UsernameValidator::validate(&username)?;

        let token_claims = self
            .registration_token_service
            .validate_registration_token(registration_token)
            .await?;
        if !token_claims.is_email_password_flow() {
            return Err(DomainError::InvalidToken);
        }

        let epoch = token_claims
            .auth_epoch
            .as_deref()
            .ok_or(DomainError::InvalidToken)?;
        let expected_password_epoch =
            crate::entity::token::parse_auth_epoch(epoch).ok_or(DomainError::InvalidToken)?;

        let user_id = token_claims
            .get_user_id()
            .map_err(|_| DomainError::InvalidToken)?;

        let user = self
            .user_read_repo
            .find_by_id(user_id)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .ok_or(DomainError::UserNotFound)?;

        // Check if registration is already complete
        if user.is_registration_complete() {
            return Err(DomainError::InvalidToken);
        }

        // Check if username is already taken
        if let Ok(Some(_)) = self.user_read_repo.find_by_username(&username).await {
            return Err(DomainError::UsernameTaken);
        }

        // The writer selects the current primary address and records delivery
        // before committing the username. A stored verifier is never mailed.
        self.session_writer
            .complete_registration(
                user_id,
                user.password_hash,
                username,
                expected_password_epoch,
            )
            .await?;

        Ok(user_id)
    }

    async fn check_username(&self, username: &str) -> Result<UsernameCheckResult, DomainError> {
        // Validate username format first
        if UsernameValidator::validate(username).is_err() {
            return Ok(UsernameCheckResult {
                available: false,
                suggestions: UsernameValidator::generate_suggestions(username),
            });
        }

        // Check if username exists
        let exists = self
            .user_read_repo
            .find_by_username(username)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .is_some();

        let result = if exists {
            UsernameCheckResult {
                available: false,
                suggestions: UsernameValidator::generate_suggestions(username),
            }
        } else {
            UsernameCheckResult {
                available: true,
                suggestions: Vec::new(),
            }
        };

        Ok(result)
    }
}
