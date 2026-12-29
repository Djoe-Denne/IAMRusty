//! Password reset use case module

use async_trait::async_trait;
use iam_domain::entity::{
    events::PasswordResetRequestedEvent, password_reset_token::PasswordResetToken,
};
use iam_domain::error::DomainError;
use iam_domain::port::repository::{
    PasswordResetTokenRepository, UserEmailRepository, UserRepository,
};
use iam_domain::service::IamOutboxUnitOfWork;
use rustycog::events::event::EventPublisher;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

/// Password reset use case errors
#[derive(Debug, Error)]
pub enum PasswordResetError {
    #[error("User not found")]
    UserNotFound,

    #[error("Invalid reset token")]
    InvalidResetToken,

    #[error("Reset token expired")]
    ResetTokenExpired,

    #[error("Reset token already used")]
    ResetTokenAlreadyUsed,

    #[error("User does not have password authentication")]
    NoPasswordAuth,

    #[error("Current password is incorrect")]
    IncorrectCurrentPassword,

    #[error("Weak password")]
    WeakPassword,

    #[error("Repository error: {0}")]
    RepositoryError(String),

    #[error("Event publishing error: {0}")]
    EventPublishingError(String),

    #[error("Service error: {0}")]
    ServiceError(String),
}

/// Request password reset request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestPasswordResetRequest {
    pub email: String,
}

/// Request password reset response (always success to prevent enumeration)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestPasswordResetResponse {
    pub message: String,
}

/// Validate reset token request
#[derive(Clone, Serialize, Deserialize)]
pub struct ValidateResetTokenRequest {
    pub reset_token: String,
}

impl std::fmt::Debug for ValidateResetTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValidateResetTokenRequest")
            .finish_non_exhaustive()
    }
}

/// Validate reset token response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidateResetTokenResponse {
    pub valid: bool,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub message: Option<String>,
    pub email: Option<String>,
}

/// Reset password request
#[derive(Clone, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    pub email: Option<String>,       // Required for unauthenticated mode
    pub reset_token: Option<String>, // Required for unauthenticated mode
    pub new_password: String,
}

impl std::fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordRequest")
            .finish_non_exhaustive()
    }
}

/// Reset password response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetPasswordResponse {
    pub message: String,
}

/// Password reset use case trait
#[async_trait]
pub trait PasswordResetUseCase: Send + Sync {
    /// Request a password reset (always returns success to prevent enumeration)
    async fn request_password_reset(
        &self,
        request: RequestPasswordResetRequest,
    ) -> Result<RequestPasswordResetResponse, PasswordResetError>;

    /// Validate a reset token
    async fn validate_reset_token(
        &self,
        request: ValidateResetTokenRequest,
    ) -> Result<ValidateResetTokenResponse, PasswordResetError>;

    /// Reset password (authenticated mode - user ID from JWT)
    async fn reset_password_authenticated(
        &self,
        user_id: Uuid,
        current_password: String,
        new_password: String,
    ) -> Result<ResetPasswordResponse, PasswordResetError>;

    /// Reset password (unauthenticated mode - using token)
    async fn reset_password_unauthenticated(
        &self,
        request: ResetPasswordRequest,
    ) -> Result<ResetPasswordResponse, PasswordResetError>;
}

/// Password reset use case implementation
pub struct PasswordResetUseCaseImpl<UR, UER, PRTR, EP, PS>
where
    UR: UserRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    PRTR: PasswordResetTokenRepository + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
    PS: PasswordService + Send + Sync,
{
    user_repository: Arc<UR>,
    user_email_repository: Arc<UER>,
    password_reset_token_repository: Arc<PRTR>,
    _event_publisher: Arc<EP>,
    password_service: Arc<PS>,
    outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    delivery: Option<delivery_envelope::SealingKey>,
    session_writer: Option<Arc<dyn iam_domain::port::repository::AuthenticationSessionWriter>>,
}

/// Password service trait for dependency injection
#[async_trait]
pub trait PasswordService: Send + Sync {
    async fn hash_password(&self, user: Uuid, password: &str)
        -> Result<String, PasswordResetError>;
    async fn verify_password(
        &self,
        user: Uuid,
        password: &str,
        hash: &str,
    ) -> Result<bool, PasswordResetError>;
}

impl<UR, UER, PRTR, EP, PS> PasswordResetUseCaseImpl<UR, UER, PRTR, EP, PS>
where
    UR: UserRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    PRTR: PasswordResetTokenRepository + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
    PS: PasswordService + Send + Sync,
{
    /// Create a new password reset use case
    pub fn new(
        user_repository: Arc<UR>,
        user_email_repository: Arc<UER>,
        password_reset_token_repository: Arc<PRTR>,
        event_publisher: Arc<EP>,
        password_service: Arc<PS>,
    ) -> Self {
        Self {
            user_repository,
            user_email_repository,
            password_reset_token_repository,
            _event_publisher: event_publisher,
            password_service,
            outbox_unit_of_work: None,
            delivery: None,
            session_writer: None,
        }
    }

    pub fn new_with_outbox_unit_of_work(
        user_repository: Arc<UR>,
        user_email_repository: Arc<UER>,
        password_reset_token_repository: Arc<PRTR>,
        event_publisher: Arc<EP>,
        password_service: Arc<PS>,
        outbox_unit_of_work: Arc<dyn IamOutboxUnitOfWork>,
    ) -> Self {
        Self {
            user_repository,
            user_email_repository,
            password_reset_token_repository,
            _event_publisher: event_publisher,
            password_service,
            outbox_unit_of_work: Some(outbox_unit_of_work),
            delivery: None,
            session_writer: None,
        }
    }

    /// Only a configured public recipient key enables new reset delivery.
    #[must_use]
    pub const fn with_delivery(mut self, key: Option<delivery_envelope::SealingKey>) -> Self {
        self.delivery = key;
        self
    }

    /// Atomic password mutation, reset-capability invalidation and session purge.
    #[must_use]
    pub fn with_session_writer(
        mut self,
        writer: Arc<dyn iam_domain::port::repository::AuthenticationSessionWriter>,
    ) -> Self {
        self.session_writer = Some(writer);
        self
    }
}

#[async_trait]
impl<UR, UER, PRTR, EP, PS> PasswordResetUseCase for PasswordResetUseCaseImpl<UR, UER, PRTR, EP, PS>
where
    UR: UserRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    PRTR: PasswordResetTokenRepository + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
    PS: PasswordService + Send + Sync,
{
    async fn request_password_reset(
        &self,
        request: RequestPasswordResetRequest,
    ) -> Result<RequestPasswordResetResponse, PasswordResetError> {
        // Always return success to prevent user enumeration
        let response = RequestPasswordResetResponse {
            message: "If your email is registered and has password authentication, you will receive a password reset link.".to_string(),
        };

        let (Some(outbox), Some(key)) = (&self.outbox_unit_of_work, &self.delivery) else {
            return Ok(response);
        };
        let Ok(Some(user_email)) = self
            .user_email_repository
            .email_by_address(&request.email)
            .await
        else {
            return Ok(response);
        };
        let Ok(Some(user)) = self.user_repository.find_by_id(user_email.user_id).await else {
            return Ok(response);
        };
        if user.password_hash.is_none() || !user.can_authenticate() {
            return Ok(response);
        }

        let normalized_email = user_email.normalized_reset_address();
        let raw_token = zeroize::Zeroizing::new(PasswordResetToken::generate_raw_token());
        let reset_token = PasswordResetToken::new(user.id, &raw_token, 24);
        let Ok(event) = PasswordResetRequestedEvent::new(
            user.id,
            user_email.email,
            &raw_token,
            reset_token.expires_at,
            key,
        ) else {
            tracing::warn!("Password reset delivery unavailable");
            return Ok(response);
        };
        drop(raw_token);
        if outbox
            .issue_password_reset_email(&normalized_email, &reset_token, event)
            .await
            .is_err()
        {
            tracing::warn!("Password reset issuance transaction failed");
        }

        Ok(response)
    }

    async fn validate_reset_token(
        &self,
        request: ValidateResetTokenRequest,
    ) -> Result<ValidateResetTokenResponse, PasswordResetError> {
        // Hash the provided token
        let token_hash = PasswordResetToken::hash_token(&request.reset_token);

        // Find the token by hash alone
        let token = self
            .password_reset_token_repository
            .find_by_token_hash(&token_hash)
            .await
            .map_err(|e| PasswordResetError::RepositoryError(e.to_string()))?
            .ok_or(PasswordResetError::InvalidResetToken)?;

        // Check token validity
        if token.is_used() {
            return Err(PasswordResetError::ResetTokenAlreadyUsed);
        }

        if token.is_expired() {
            return Err(PasswordResetError::ResetTokenExpired);
        }

        let user = self
            .user_repository
            .find_by_id(token.user_id)
            .await
            .map_err(|e| PasswordResetError::RepositoryError(e.to_string()))?
            .ok_or(PasswordResetError::InvalidResetToken)?;
        if !user.can_authenticate() {
            return Err(PasswordResetError::InvalidResetToken);
        }

        // Get user email for response
        let user_email = if let Ok(Some(user_email)) = self
            .user_email_repository
            .primary_email_for_user(token.user_id)
            .await
        {
            Some(user_email.email)
        } else {
            None
        };

        Ok(ValidateResetTokenResponse {
            valid: true,
            expires_at: Some(token.expires_at),
            message: None,
            email: user_email,
        })
    }

    async fn reset_password_authenticated(
        &self,
        user_id: Uuid,
        current_password: String,
        new_password: String,
    ) -> Result<ResetPasswordResponse, PasswordResetError> {
        // Find user
        let user = self
            .user_repository
            .find_by_id(user_id)
            .await
            .map_err(|e| PasswordResetError::RepositoryError(e.to_string()))?
            .ok_or(PasswordResetError::UserNotFound)?;

        // Verify current password
        if let Some(password_hash) = &user.password_hash {
            if !self
                .password_service
                .verify_password(user_id, &current_password, password_hash)
                .await?
            {
                return Err(PasswordResetError::IncorrectCurrentPassword);
            }
        } else {
            return Err(PasswordResetError::NoPasswordAuth);
        }

        // Hash new password
        let password_hash = self
            .password_service
            .hash_password(user_id, &new_password)
            .await?;

        self.session_writer
            .as_ref()
            .ok_or_else(|| {
                PasswordResetError::ServiceError("session writer not configured".into())
            })?
            .change_password(user_id, user.password_hash, password_hash)
            .await
            .map_err(|error| match error {
                DomainError::InvalidToken => PasswordResetError::IncorrectCurrentPassword,
                _ => {
                    PasswordResetError::RepositoryError("password change transaction failed".into())
                }
            })?;

        Ok(ResetPasswordResponse {
            message: "Password has been successfully changed".to_string(),
        })
    }

    async fn reset_password_unauthenticated(
        &self,
        request: ResetPasswordRequest,
    ) -> Result<ResetPasswordResponse, PasswordResetError> {
        let reset_token = request
            .reset_token
            .ok_or(PasswordResetError::InvalidResetToken)?;

        // Hash the provided token
        let token_hash = PasswordResetToken::hash_token(&reset_token);

        // Find and validate the token by hash
        let token = self
            .password_reset_token_repository
            .find_by_token_hash(&token_hash)
            .await
            .map_err(|e| PasswordResetError::RepositoryError(e.to_string()))?
            .ok_or(PasswordResetError::InvalidResetToken)?;

        // Check token validity
        if token.is_used() {
            return Err(PasswordResetError::ResetTokenAlreadyUsed);
        }

        if token.is_expired() {
            return Err(PasswordResetError::ResetTokenExpired);
        }

        let user = self
            .user_repository
            .find_by_id(token.user_id)
            .await
            .map_err(|e| PasswordResetError::RepositoryError(e.to_string()))?
            .ok_or(PasswordResetError::InvalidResetToken)?;
        if !user.can_authenticate() {
            return Err(PasswordResetError::InvalidResetToken);
        }

        // Hash new password
        let password_hash = self
            .password_service
            .hash_password(token.user_id, &request.new_password)
            .await?;

        self.session_writer
            .as_ref()
            .ok_or_else(|| {
                PasswordResetError::ServiceError("session writer not configured".into())
            })?
            .recover_password(token.user_id, user.password_hash, password_hash, token_hash)
            .await
            .map_err(|error| match error {
                DomainError::InvalidToken => PasswordResetError::InvalidResetToken,
                _ => {
                    PasswordResetError::RepositoryError("password reset transaction failed".into())
                }
            })?;

        Ok(ResetPasswordResponse {
            message: "Password has been successfully reset".to_string(),
        })
    }
}
