use async_trait::async_trait;
use std::sync::Arc;

use super::IamOutboxUnitOfWork;
use crate::entity::{
    events::{DomainEvent, UserSignedUpEvent},
    user_email::UserEmail,
};
use crate::error::DomainError;
use crate::port::{
    repository::{EmailVerificationRepository, UserEmailRepository, UserReadRepository},
    service::RegistrationTokenService,
};
use crate::utils;
use rustycog::events::event::EventPublisher;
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
pub struct RegistrationServiceImpl<UR, UER, EVR, RTS, EP>
where
    UR: UserReadRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    user_read_repo: Arc<UR>,
    user_email_repo: Arc<UER>,
    email_verification_repo: Arc<EVR>,
    registration_token_service: Arc<RTS>,
    event_publisher: Arc<EP>,
    outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    session_writer: Option<Arc<dyn crate::port::repository::AuthenticationSessionWriter>>,
}

pub struct RegistrationServiceDependencies<UR, UER, EVR, RTS, EP>
where
    UR: UserReadRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    pub user_read_repo: Arc<UR>,
    pub user_email_repo: Arc<UER>,
    pub email_verification_repo: Arc<EVR>,
    pub registration_token_service: Arc<RTS>,
    pub event_publisher: Arc<EP>,
}

impl<UR, UER, EVR, RTS, EP> RegistrationServiceImpl<UR, UER, EVR, RTS, EP>
where
    UR: UserReadRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
{
    #[must_use]
    pub fn new(dependencies: RegistrationServiceDependencies<UR, UER, EVR, RTS, EP>) -> Self {
        Self::from_parts(dependencies, None)
    }

    pub fn new_with_outbox_unit_of_work(
        dependencies: RegistrationServiceDependencies<UR, UER, EVR, RTS, EP>,
        outbox_unit_of_work: Arc<dyn IamOutboxUnitOfWork>,
    ) -> Self {
        Self::from_parts(dependencies, Some(outbox_unit_of_work))
    }

    fn from_parts(
        dependencies: RegistrationServiceDependencies<UR, UER, EVR, RTS, EP>,
        outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    ) -> Self {
        Self {
            user_read_repo: dependencies.user_read_repo,
            user_email_repo: dependencies.user_email_repo,
            email_verification_repo: dependencies.email_verification_repo,
            registration_token_service: dependencies.registration_token_service,
            event_publisher: dependencies.event_publisher,
            outbox_unit_of_work,
            session_writer: None,
        }
    }

    #[must_use]
    pub fn with_session_writer(
        mut self,
        writer: Arc<dyn crate::port::repository::AuthenticationSessionWriter>,
    ) -> Self {
        self.session_writer = Some(writer);
        self
    }

    async fn record_or_publish_event(
        &self,
        event: Box<dyn rustycog::events::event::DomainEvent + 'static>,
    ) -> Result<(), String> {
        if let Some(outbox_unit_of_work) = &self.outbox_unit_of_work {
            outbox_unit_of_work
                .record_event(event)
                .await
                .map_err(|e| e.to_string())
        } else {
            self.event_publisher
                .publish(event.as_ref())
                .await
                .map_err(|e| e.to_string())
        }
    }

    async fn record_user_signed_up(
        &self,
        user_id: uuid::Uuid,
        user_email: &UserEmail,
        username: &str,
    ) {
        let verification_token = if user_email.is_verified {
            None
        } else if let Ok(Some(verification)) = self
            .email_verification_repo
            .find_by_email(&user_email.email)
            .await
        {
            Some(verification.verification_token)
        } else {
            tracing::warn!(
                "No verification token found for unverified email: {}",
                user_email.email
            );
            None
        };

        // Telegraph builds the verification link using this URL and token.
        let event = DomainEvent::UserSignedUp(UserSignedUpEvent::new(
            user_id,
            user_email.email.clone(),
            username.to_owned(),
            user_email.is_verified,
            verification_token,
            Some(utils::UrlUtils::build_verification_url()),
        ));

        if let Err(e) = self.record_or_publish_event(event.into()).await {
            tracing::warn!("Failed to record/publish UserSignedUp event: {}", e);
        }
    }
}

#[async_trait]
impl<UR, UER, EVR, RTS, EP> RegistrationService for RegistrationServiceImpl<UR, UER, EVR, RTS, EP>
where
    UR: UserReadRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
    <UR as UserReadRepository>::Error: std::error::Error + Send + Sync + 'static,
    <UER as UserEmailRepository>::Error: std::error::Error + Send + Sync + 'static,
    <EVR as EmailVerificationRepository>::Error: std::error::Error + Send + Sync + 'static,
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

        // Get user's primary email
        let user_email = self
            .user_email_repo
            .find_by_user_id(user_id)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .into_iter()
            .find(|email| email.is_primary)
            .ok_or_else(|| DomainError::RepositoryError("Primary email not found".to_string()))?;

        self.session_writer
            .as_ref()
            .ok_or_else(|| DomainError::RepositoryError("session writer not configured".into()))?
            .complete_registration(
                user_id,
                user.password_hash,
                username.clone(),
                expected_password_epoch,
            )
            .await?;

        self.record_user_signed_up(user_id, &user_email, &username)
            .await;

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
