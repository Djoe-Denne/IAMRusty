use async_trait::async_trait;
use std::sync::Arc;

use super::IamOutboxUnitOfWork;
use crate::entity::{
    events::{DomainEvent, UserSignedUpEvent},
    user::User,
    user_email::UserEmail,
};
use crate::error::DomainError;
use crate::port::{
    repository::{
        EmailVerificationRepository, UserEmailRepository, UserReadRepository, UserWriteRepository,
    },
    service::{AuthTokenService, RegistrationTokenService},
};
use crate::utils;
use rustycog::events::event::EventPublisher;

/// Registration completion result
#[derive(Debug)]
pub struct RegistrationCompletionResult {
    pub user: User,
    pub user_email: UserEmail,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
}

/// Browser registration must never mint credentials, including verified drafts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RegistrationCompletionMode {
    LegacySession,
    BrowserVerificationOnly,
}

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
    /// Complete user registration with username
    async fn complete_registration(
        &self,
        registration_token: &str,
        username: String,
    ) -> Result<RegistrationCompletionResult, DomainError>;

    /// Alternate implementations must explicitly opt in to token-free completion.
    async fn complete_registration_with_mode(
        &self,
        _registration_token: &str,
        _username: String,
        _mode: RegistrationCompletionMode,
    ) -> Result<RegistrationCompletionResult, DomainError> {
        Err(DomainError::InvalidToken)
    }

    /// Check username availability
    async fn check_username(&self, username: &str) -> Result<UsernameCheckResult, DomainError>;
}

/// Registration service implementation
pub struct RegistrationServiceImpl<UR, UW, UER, EVR, RTS, TS, EP>
where
    UR: UserReadRepository,
    UW: UserWriteRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    RTS: RegistrationTokenService,
    TS: AuthTokenService,
    EP: EventPublisher<DomainError>,
{
    user_read_repo: Arc<UR>,
    _user_write_repo: Arc<UW>,
    user_email_repo: Arc<UER>,
    email_verification_repo: Arc<EVR>,
    registration_token_service: Arc<RTS>,
    token_service: Arc<TS>,
    event_publisher: Arc<EP>,
    outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    session_writer: Option<Arc<dyn crate::port::repository::AuthenticationSessionWriter>>,
}

pub struct RegistrationServiceDependencies<UR, UW, UER, EVR, RTS, TS, EP>
where
    UR: UserReadRepository,
    UW: UserWriteRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    RTS: RegistrationTokenService,
    TS: AuthTokenService,
    EP: EventPublisher<DomainError>,
{
    pub user_read_repo: Arc<UR>,
    pub user_write_repo: Arc<UW>,
    pub user_email_repo: Arc<UER>,
    pub email_verification_repo: Arc<EVR>,
    pub registration_token_service: Arc<RTS>,
    pub token_service: Arc<TS>,
    pub event_publisher: Arc<EP>,
}

impl<UR, UW, UER, EVR, RTS, TS, EP> RegistrationServiceImpl<UR, UW, UER, EVR, RTS, TS, EP>
where
    UR: UserReadRepository + Send + Sync,
    UW: UserWriteRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    TS: AuthTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
{
    #[must_use]
    pub fn new(
        dependencies: RegistrationServiceDependencies<UR, UW, UER, EVR, RTS, TS, EP>,
    ) -> Self {
        Self::from_parts(dependencies, None)
    }

    pub fn new_with_outbox_unit_of_work(
        dependencies: RegistrationServiceDependencies<UR, UW, UER, EVR, RTS, TS, EP>,
        outbox_unit_of_work: Arc<dyn IamOutboxUnitOfWork>,
    ) -> Self {
        Self::from_parts(dependencies, Some(outbox_unit_of_work))
    }

    fn from_parts(
        dependencies: RegistrationServiceDependencies<UR, UW, UER, EVR, RTS, TS, EP>,
        outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    ) -> Self {
        Self {
            user_read_repo: dependencies.user_read_repo,
            _user_write_repo: dependencies.user_write_repo,
            user_email_repo: dependencies.user_email_repo,
            email_verification_repo: dependencies.email_verification_repo,
            registration_token_service: dependencies.registration_token_service,
            token_service: dependencies.token_service,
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

    async fn completion_tokens(
        &self,
        user: &User,
        email_verified: bool,
        mode: RegistrationCompletionMode,
    ) -> Result<(String, String, Option<crate::entity::token::RefreshToken>), DomainError> {
        if !email_verified || mode == RegistrationCompletionMode::BrowserVerificationOnly {
            return Ok((String::new(), String::new(), None));
        }
        let access = self
            .token_service
            .generate_access_token(user.id, user.auth_epoch)
            .await
            .map_err(|error| DomainError::TokenServiceError(error.to_string()))?;
        let refresh = self
            .token_service
            .generate_refresh_token(user.id, user.auth_epoch)
            .await
            .map_err(|error| DomainError::TokenServiceError(error.to_string()))?;
        Ok((access.token, refresh.token.clone(), Some(refresh)))
    }
}

#[async_trait]
impl<UR, UW, UER, EVR, RTS, TS, EP> RegistrationService
    for RegistrationServiceImpl<UR, UW, UER, EVR, RTS, TS, EP>
where
    UR: UserReadRepository + Send + Sync,
    UW: UserWriteRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    TS: AuthTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
    <UR as UserReadRepository>::Error: std::error::Error + Send + Sync + 'static,
    <UW as UserWriteRepository>::Error: std::error::Error + Send + Sync + 'static,
    <UER as UserEmailRepository>::Error: std::error::Error + Send + Sync + 'static,
    <EVR as EmailVerificationRepository>::Error: std::error::Error + Send + Sync + 'static,
    <TS as AuthTokenService>::Error: std::error::Error + Send + Sync + 'static,
{
    async fn complete_registration(
        &self,
        registration_token: &str,
        username: String,
    ) -> Result<RegistrationCompletionResult, DomainError> {
        self.complete_registration_with_mode(
            registration_token,
            username,
            RegistrationCompletionMode::LegacySession,
        )
        .await
    }

    async fn complete_registration_with_mode(
        &self,
        registration_token: &str,
        username: String,
        mode: RegistrationCompletionMode,
    ) -> Result<RegistrationCompletionResult, DomainError> {
        UsernameValidator::validate(&username)?;

        let token_claims = self
            .registration_token_service
            .validate_registration_token(registration_token)
            .await?;
        if !token_claims.is_email_password_flow() {
            return Err(DomainError::InvalidToken);
        }

        // Legacy tokens omitted the epoch. Treat those as epoch zero so
        // they cannot cross a verified password recovery.
        let epoch = token_claims.auth_epoch.as_deref().unwrap_or("0");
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

        let (access_token, refresh_token, session) = self
            .completion_tokens(&user, user_email.is_verified, mode)
            .await?;
        let updated_user = self
            .session_writer
            .as_ref()
            .ok_or_else(|| DomainError::RepositoryError("session writer not configured".into()))?
            .complete_registration(
                user_id,
                user.password_hash,
                username.clone(),
                session,
                Some(expected_password_epoch),
            )
            .await?;

        self.record_user_signed_up(user_id, &user_email, &username)
            .await;

        let expires_in = if access_token.is_empty() { 0 } else { 900 };

        Ok(RegistrationCompletionResult {
            user: updated_user,
            user_email,
            access_token,
            refresh_token,
            expires_in,
        })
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
