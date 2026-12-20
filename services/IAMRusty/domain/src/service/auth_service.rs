//! Authentication service for email/password operations

use crate::entity::{
    email_verification::EmailVerification,
    events::{DomainEvent, UserEmailVerifiedEvent, UserLoggedInEvent, UserSignedUpEvent},
    user::User,
    user_email::UserEmail,
};
use crate::error::DomainError;
use crate::port::{
    repository::{
        AuthenticationSessionWriter, EmailVerificationRepository, UserEmailRepository,
        UserRepository,
    },
    service::RegistrationTokenService,
    totp::{PasswordFactorProof, TotpEnrollment, TotpError, TotpStatus, TotpStore},
};
use async_trait::async_trait;
use rustycog::events::event::EventPublisher;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;
use tracing::debug;
use uuid::Uuid;

use super::IamOutboxUnitOfWork;
use crate::utils;

/// Authentication service errors
#[derive(Debug, Error)]
pub enum AuthError {
    #[error("User already exists")]
    UserAlreadyExists,

    #[error("User not found")]
    UserNotFound,

    #[error("Invalid credentials")]
    InvalidCredentials,

    /// Browser-only feedback after verifying a current password snapshot.
    #[error("Registration incomplete")]
    RegistrationIncomplete,

    #[error("Weak password")]
    WeakPassword,

    #[error("Invalid email format")]
    InvalidEmail,

    #[error("Email not verified")]
    EmailNotVerified,

    #[error("Email not found")]
    EmailNotFound,

    #[error("Email already verified")]
    EmailAlreadyVerified,

    #[error("Invalid verification token")]
    InvalidVerificationToken,

    #[error("Verification token expired")]
    VerificationTokenExpired,

    #[error("Repository error: {0}")]
    RepositoryError(#[from] DomainError),

    #[error("Event publishing error: {0}")]
    EventPublishingError(String),

    #[error("Password hashing error: {0}")]
    PasswordHashingError(String),

    #[error("Verification token generation error: {0}")]
    VerificationTokenGenerationError(String),
}

/// Signup request
pub struct SignupRequest {
    pub email: String,
    pub password: String,
}

/// Verify email request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyEmailRequest {
    pub email: String,
    pub verification_token: String,
}

/// Verify email response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyEmailResponse {
    pub message: String,
}

/// Resend verification email request
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResendVerificationEmailRequest {
    pub email: String,
}

/// Resend verification email response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResendVerificationEmailResponse {
    pub message: String,
}

/// Password service trait for dependency injection
#[async_trait]
pub trait PasswordService: Send + Sync {
    async fn hash_password(&self, user: Uuid, password: &str) -> Result<String, AuthError>;
    async fn verify_password(
        &self,
        user: Uuid,
        password: &str,
        hash: &str,
    ) -> Result<bool, AuthError>;
    /// # Errors
    /// Rejects records outside the current profile or its permitted overlap.
    fn needs_upgrade(&self, hash: &str) -> Result<bool, AuthError>;
}

#[async_trait]
pub trait SignupTransaction: Send + Sync {
    async fn create_incomplete_user_with_verification(
        &self,
        user: User,
        user_email: UserEmail,
        email_verification: EmailVerification,
    ) -> Result<User, DomainError>;
}

/// Authentication service for email/password operations
pub struct AuthService<UR, UER, EVR, PS, RTS, EP>
where
    UR: UserRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    PS: PasswordService,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    user_repository: Arc<UR>,
    user_email_repository: Arc<UER>,
    email_verification_repository: Arc<EVR>,
    password_service: Arc<PS>,
    registration_token_service: Arc<RTS>,
    event_publisher: Arc<EP>,
    signup_transaction: Option<Arc<dyn SignupTransaction>>,
    outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    totp_store: Option<Arc<dyn TotpStore>>,
    session_writer: Option<Arc<dyn AuthenticationSessionWriter>>,
}

pub struct AuthServiceDependencies<UR, UER, EVR, PS, RTS, EP>
where
    UR: UserRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    PS: PasswordService,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    pub user_repository: Arc<UR>,
    pub user_email_repository: Arc<UER>,
    pub email_verification_repository: Arc<EVR>,
    pub password_service: Arc<PS>,
    pub registration_token_service: Arc<RTS>,
    pub event_publisher: Arc<EP>,
}

impl<UR, UER, EVR, PS, RTS, EP> AuthService<UR, UER, EVR, PS, RTS, EP>
where
    UR: UserRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    PS: PasswordService,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    #[must_use]
    pub fn new(dependencies: AuthServiceDependencies<UR, UER, EVR, PS, RTS, EP>) -> Self {
        Self::from_parts(dependencies, None, None)
    }

    pub fn new_with_signup_transaction(
        dependencies: AuthServiceDependencies<UR, UER, EVR, PS, RTS, EP>,
        signup_transaction: Arc<dyn SignupTransaction>,
    ) -> Self {
        Self::from_parts(dependencies, Some(signup_transaction), None)
    }

    pub fn new_with_signup_transaction_and_outbox(
        dependencies: AuthServiceDependencies<UR, UER, EVR, PS, RTS, EP>,
        signup_transaction: Arc<dyn SignupTransaction>,
        outbox_unit_of_work: Arc<dyn IamOutboxUnitOfWork>,
    ) -> Self {
        Self::from_parts(
            dependencies,
            Some(signup_transaction),
            Some(outbox_unit_of_work),
        )
    }

    fn from_parts(
        dependencies: AuthServiceDependencies<UR, UER, EVR, PS, RTS, EP>,
        signup_transaction: Option<Arc<dyn SignupTransaction>>,
        outbox_unit_of_work: Option<Arc<dyn IamOutboxUnitOfWork>>,
    ) -> Self {
        Self {
            user_repository: dependencies.user_repository,
            user_email_repository: dependencies.user_email_repository,
            email_verification_repository: dependencies.email_verification_repository,
            password_service: dependencies.password_service,
            registration_token_service: dependencies.registration_token_service,
            event_publisher: dependencies.event_publisher,
            signup_transaction,
            outbox_unit_of_work,
            totp_store: None,
            session_writer: None,
        }
    }

    /// Bind the writer authority for authenticator enrollment and factor checks.
    #[must_use]
    pub fn with_totp_store(mut self, store: Arc<dyn TotpStore>) -> Self {
        self.totp_store = Some(store);
        self
    }

    fn totp_store(&self) -> Result<&dyn TotpStore, TotpError> {
        self.totp_store.as_deref().ok_or(TotpError::Unavailable)
    }

    /// Bind the writer authority for password verification state.
    #[must_use]
    pub fn with_session_writer(mut self, writer: Arc<dyn AuthenticationSessionWriter>) -> Self {
        self.session_writer = Some(writer);
        self
    }

    fn session_writer(&self) -> Result<&dyn AuthenticationSessionWriter, AuthError> {
        self.session_writer.as_deref().ok_or_else(|| {
            DomainError::RepositoryError("password verification service unavailable".into()).into()
        })
    }

    async fn verify_login_password(
        verifier: &PS,
        writer: &dyn AuthenticationSessionWriter,
        user: &mut User,
        password: &str,
    ) -> Result<bool, AuthError> {
        let Some(binding) = user.password_hash.as_deref() else {
            return Ok(false);
        };
        if !verifier.verify_password(user.id, password, binding).await? {
            // Login and signup dispatch once: an ambiguous commit cannot
            // replay the debit for the same submitted password.
            writer.record_password_mismatch(user.id, binding).await?;
            return Ok(false);
        }
        if verifier.needs_upgrade(binding)? {
            let replacement = verifier.hash_password(user.id, password).await?;
            // Recheck the overlap after the new derivation. A concurrent reset
            // or disablement invalidates this proof, even for the same password.
            if !verifier.needs_upgrade(binding)?
                || !writer
                    .upgrade_password_binding(user.id, user.auth_epoch, binding, &replacement)
                    .await?
            {
                return Ok(false);
            }
            user.password_hash = Some(replacement);
        }
        Ok(true)
    }

    /// Generate a verification token using UUID v4
    /// Simple, secure, and doesn't require crypto dependencies
    /// In test/QA mode, returns a static token for predictable testing
    fn generate_verification_token() -> String {
        #[cfg(any(test, feature = "test-mode"))]
        {
            debug!("Generating test/QA verification token");
            "VALIDATION_TOKEN".to_string()
        }
        #[cfg(not(any(test, feature = "test-mode")))]
        Uuid::new_v4().to_string()
    }
}

impl<UR, UER, EVR, PS, RTS, EP> AuthService<UR, UER, EVR, PS, RTS, EP>
where
    UR: UserRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    PS: PasswordService + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
{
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

    /// Start or resume an incomplete email/password registration.
    /// The returned credential is confined to the browser draft store.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] if the email is already fully registered, the user cannot be
    /// loaded or persisted, password hashing fails, or token generation fails.
    pub async fn signup(&self, request: SignupRequest) -> Result<String, AuthError> {
        if let Ok(Some(existing_email)) = self
            .user_email_repository
            .email_by_address(&request.email)
            .await
        {
            return self.signup_existing_email(request, existing_email).await;
        }
        self.signup_new_user(request).await
    }

    async fn signup_existing_email(
        &self,
        request: SignupRequest,
        existing_email: UserEmail,
    ) -> Result<String, AuthError> {
        let writer = self.session_writer()?;
        let mut existing_user = writer
            .find_password_user(existing_email.user_id)
            .await?
            .ok_or(AuthError::UserAlreadyExists)?;

        if existing_user.is_registration_complete() {
            return Err(AuthError::UserAlreadyExists);
        }

        if !Self::verify_login_password(
            &self.password_service,
            writer,
            &mut existing_user,
            &request.password,
        )
        .await?
        {
            return Err(AuthError::UserAlreadyExists);
        }
        let stored_hash = existing_user
            .password_hash
            .as_deref()
            .ok_or(AuthError::UserAlreadyExists)?;
        if !writer
            .can_continue_password_registration(existing_user.id, stored_hash)
            .await?
        {
            return Err(AuthError::UserAlreadyExists);
        }

        self.registration_token_service
            .generate_registration_token(existing_user.id, request.email, existing_user.auth_epoch)
            .await
            .map_err(AuthError::RepositoryError)
    }

    async fn signup_new_user(&self, request: SignupRequest) -> Result<String, AuthError> {
        let mut user = User::new_incomplete(None);
        let password_hash = self
            .password_service
            .hash_password(user.id, &request.password)
            .await?;
        user.update_password(password_hash);
        let user_email = UserEmail::new(user.id, request.email.clone(), true, false);
        let email_verification = EmailVerification::new(
            request.email.clone(),
            Self::generate_verification_token(),
            24,
        );

        let created_user = if let Some(signup_transaction) = &self.signup_transaction {
            signup_transaction
                .create_incomplete_user_with_verification(user, user_email, email_verification)
                .await
                .map_err(AuthError::RepositoryError)?
        } else {
            let created_user = self.user_repository.create(user).await.map_err(|e| {
                AuthError::RepositoryError(DomainError::RepositoryError(e.to_string()))
            })?;
            self.user_email_repository
                .create(user_email)
                .await
                .map_err(|e| {
                    AuthError::RepositoryError(DomainError::RepositoryError(e.to_string()))
                })?;
            self.email_verification_repository
                .create(&email_verification)
                .await
                .map_err(|e| {
                    AuthError::RepositoryError(DomainError::RepositoryError(e.to_string()))
                })?;
            created_user
        };

        self.registration_token_service
            .generate_registration_token(created_user.id, request.email, created_user.auth_epoch)
            .await
            .map_err(AuthError::RepositoryError)
    }

    async fn verify_password_candidate(
        &self,
        email: &str,
        password: &str,
    ) -> Result<(User, UserEmail), AuthError> {
        // The browser has already consumed the proof and charged the attempt.
        // A malformed input gives no evidence of an account-specific mismatch.
        if !super::password_authentication::accepts_password_input(password) {
            return Err(AuthError::InvalidCredentials);
        }
        let address = self
            .user_email_repository
            .email_by_address(email)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?;
        let writer = self.session_writer()?;
        let candidate = match &address {
            Some(email) => writer.find_password_user(email.user_id).await?,
            None => None,
        };
        let (Some(mut user), Some(user_email)) = (candidate, address) else {
            // Charge the same expensive work and provider dependency for
            // unknown, disabled and passwordless accounts. Nothing is retained.
            drop(
                self.password_service
                    .hash_password(Uuid::nil(), password)
                    .await?,
            );
            return Err(AuthError::InvalidCredentials);
        };
        if !Self::verify_login_password(&self.password_service, writer, &mut user, password).await?
        {
            return Err(AuthError::InvalidCredentials);
        }
        Ok((user, user_email))
    }

    /// Verify a password account without issuing credentials or continuations.
    ///
    /// # Errors
    /// Wrong or stale credentials stay generic. A correct current password may
    /// report the pending registration stage; dependencies fail closed.
    /// The returned snapshot never grants account admission.
    pub async fn prepare_browser_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<super::password_authentication::PreparedPasswordAuthentication, AuthError> {
        let (user, user_email) = self.verify_password_candidate(email, password).await?;
        self.check_browser_registration_stage(&user, &user_email)
            .await?;
        Ok(
            super::password_authentication::PreparedPasswordAuthentication {
                user_id: user.id,
                auth_epoch: user.auth_epoch,
                verified_email_id: user_email.id,
                password_hash: user.password_hash.ok_or(AuthError::InvalidCredentials)?,
            },
        )
    }

    async fn check_browser_registration_stage(
        &self,
        user: &User,
        user_email: &UserEmail,
    ) -> Result<(), AuthError> {
        if user.username.is_some() && user_email.is_verified {
            // Authenticated finalization retains its existing locked writer fence.
            return Ok(());
        }
        // Password verification may have raced recovery, disablement, completion,
        // or verification. Never disclose a stage based on that stale snapshot.
        let current = self
            .session_writer()?
            .find_password_user(user.id)
            .await?
            .ok_or(AuthError::InvalidCredentials)?;
        if current.auth_epoch != user.auth_epoch
            || current.password_hash != user.password_hash
            || current.username != user.username
        {
            return Err(AuthError::InvalidCredentials);
        }
        let current_email = self
            .user_email_repository
            .email_by_address(&user_email.email)
            .await
            .map_err(|error| {
                AuthError::RepositoryError(DomainError::RepositoryError(error.to_string()))
            })?
            .ok_or(AuthError::InvalidCredentials)?;
        // Ownership and address-snapshot identity are separate UUID domains.
        if current_email.user_id != user.id {
            return Err(AuthError::InvalidCredentials);
        }
        if current_email.id != user_email.id || current_email.is_verified != user_email.is_verified
        {
            return Err(AuthError::InvalidCredentials);
        }
        if user.username.is_none() {
            Err(AuthError::RegistrationIncomplete)
        } else {
            Err(AuthError::EmailNotVerified)
        }
    }

    /// Prepare a factor proof without consuming it or issuing credentials.
    ///
    /// # Errors
    /// Uses the existing required/invalid/throttled/unavailable factor semantics.
    /// A final writer transaction must revalidate and consume this proof.
    pub async fn prepare_browser_password_factor(
        &self,
        snapshot: &super::password_authentication::PreparedPasswordAuthentication,
        code: Option<&str>,
    ) -> Result<PasswordFactorProof, TotpError> {
        self.totp_store()?
            .verify_login(snapshot.user_id, &snapshot.password_hash, code)
            .await
    }

    /// Publish the existing event only after the password session is committed.
    pub async fn publish_password_login(&self, user_id: Uuid, email: String) {
        let event: Box<dyn rustycog::events::event::DomainEvent + 'static> =
            DomainEvent::UserLoggedIn(UserLoggedInEvent::new(
                user_id,
                email,
                "email_password".into(),
            ))
            .into();
        if self.event_publisher.publish(event.as_ref()).await.is_err() {
            tracing::warn!("Failed to publish UserLoggedIn event");
        }
    }

    /// Read current factor state and account eligibility without provisioning a key.
    ///
    /// # Errors
    /// Returns an error when the factor store or account is unavailable.
    pub async fn totp_status(&self, user_id: Uuid) -> Result<TotpStatus, TotpError> {
        self.totp_store()?.status(user_id).await
    }

    /// Start an inactive enrollment for the authenticated platform account.
    ///
    /// # Errors
    /// Rejects ineligible accounts, an existing active factor, or unavailable storage.
    pub async fn begin_totp(&self, user_id: Uuid) -> Result<TotpEnrollment, TotpError> {
        self.totp_store()?.begin(user_id).await
    }

    /// Reauthenticate the account and activate its matching pending enrollment.
    ///
    /// # Errors
    /// Rejects stale enrollment, bad credentials, or unavailable storage.
    pub async fn confirm_totp(
        &self,
        user_id: Uuid,
        id: Uuid,
        current_password: &str,
        code: &str,
    ) -> Result<String, TotpError> {
        let store = self.totp_store()?;
        let user = self
            .user_repository
            .find_by_id(user_id)
            .await
            .map_err(|_| TotpError::Unavailable)?
            .ok_or(TotpError::InvalidProof)?;
        let hash = user.password_hash.ok_or(TotpError::InvalidProof)?;
        if !self
            .password_service
            .verify_password(user_id, current_password, &hash)
            .await
            .map_err(|_| TotpError::Unavailable)?
        {
            return Err(TotpError::InvalidProof);
        }
        store.confirm(user_id, id, &hash, code).await
    }

    /// Discard the matching pending enrollment without changing login policy.
    ///
    /// # Errors
    /// Rejects a missing pending enrollment or unavailable storage.
    pub async fn cancel_totp(&self, user_id: Uuid, id: Uuid) -> Result<(), TotpError> {
        self.totp_store()?.cancel(user_id, id).await
    }

    /// Confirm an email address with a verification token.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] if the email or token is missing or invalid, the token
    /// is expired, the email is already verified, or persistence fails.
    pub async fn verify_email(
        &self,
        request: VerifyEmailRequest,
    ) -> Result<VerifyEmailResponse, AuthError> {
        debug!("Verifying email: {}", request.email);
        // Find verification token
        let verification = self
            .email_verification_repository
            .find_by_email_and_token(&request.email, &request.verification_token)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?;

        let Some(verification) = verification else {
            return Err(self.verification_lookup_error(&request.email).await?);
        };

        // Check if token is expired
        if verification.is_expired() {
            return Err(AuthError::VerificationTokenExpired);
        }

        // Find user email
        let mut user_email = self
            .user_email_repository
            .email_by_address(&request.email)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?
            .ok_or(AuthError::EmailNotFound)?;

        // Check if already verified
        if user_email.is_verified {
            return Err(AuthError::EmailAlreadyVerified);
        }

        // Mark email as verified
        user_email.verify();
        let updated_email = self
            .user_email_repository
            .update(user_email)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?;

        self.cleanup_used_verification_token(verification.id, &request.email)
            .await;

        // Publish UserEmailVerified event
        let event = DomainEvent::UserEmailVerified(UserEmailVerifiedEvent::new(
            updated_email.user_id,
            request.email,
        ));

        if let Err(e) = self.record_or_publish_event(event.into()).await {
            tracing::warn!("Failed to record/publish UserEmailVerified event: {}", e);
            // Don't fail the verification for event publishing errors
        }

        Ok(VerifyEmailResponse {
            message: "Email verified successfully".to_string(),
        })
    }

    async fn verification_lookup_error(&self, email: &str) -> Result<AuthError, AuthError> {
        let user_email_exists = self
            .user_email_repository
            .email_by_address(email)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?
            .is_some();
        if user_email_exists {
            Ok(AuthError::InvalidVerificationToken)
        } else {
            Ok(AuthError::EmailNotFound)
        }
    }

    async fn cleanup_used_verification_token(&self, verification_id: Uuid, email: &str) {
        if let Err(e) = self
            .email_verification_repository
            .delete_by_id(verification_id)
            .await
        {
            tracing::warn!(
                "Failed to delete verification token after successful verification: {e}"
            );
            if let Err(e2) = self
                .email_verification_repository
                .delete_by_email(email)
                .await
            {
                tracing::error!("Failed to delete verification token by email as fallback: {e2}");
            }
        }
    }

    /// Request another verification email for an unverified address.
    ///
    /// # Errors
    ///
    /// Returns [`AuthError`] if the email lookup fails at the repository.
    pub async fn resend_verification_email(
        &self,
        request: ResendVerificationEmailRequest,
    ) -> Result<ResendVerificationEmailResponse, AuthError> {
        // Find user by email
        let user_email_result = self
            .user_email_repository
            .email_by_address(&request.email)
            .await
            .map_err(|e| AuthError::RepositoryError(DomainError::RepositoryError(e.to_string())))?;

        // For security reasons (prevent user enumeration), always return success response
        // but only perform actions if the email exists and is unverified
        match user_email_result {
            Some(user_email) if !user_email.is_verified => {
                self.resend_unverified_email(&request.email, user_email.user_id)
                    .await;
            }
            Some(_) => {
                // Email is already verified - log but don't reveal this information
                tracing::debug!(
                    "Resend verification requested for already verified email: {}",
                    request.email
                );
            }
            None => {
                // Email not found - log but don't reveal this information
                tracing::debug!(
                    "Resend verification requested for non-existent email: {}",
                    request.email
                );
            }
        }

        // Always return success response to prevent user enumeration attacks
        Ok(ResendVerificationEmailResponse {
            message:
                "If your email is registered and unverified, a verification email has been sent."
                    .to_string(),
        })
    }

    async fn resend_unverified_email(&self, email: &str, user_id: Uuid) {
        if let Err(e) = self
            .email_verification_repository
            .delete_by_email(email)
            .await
        {
            tracing::warn!(
                "Failed to delete existing verification tokens for {}: {}",
                email,
                e
            );
        }

        let email_verification =
            EmailVerification::new(email.to_string(), Self::generate_verification_token(), 24);

        if let Err(e) = self
            .email_verification_repository
            .create(&email_verification)
            .await
        {
            tracing::error!("Failed to create verification token: {}", e);
            return;
        }

        self.publish_resend_verification_event(email, user_id, &email_verification)
            .await;
    }

    async fn publish_resend_verification_event(
        &self,
        email: &str,
        user_id: Uuid,
        email_verification: &EmailVerification,
    ) {
        let Ok(Some(user)) = self.user_repository.find_by_id(user_id).await else {
            return;
        };

        let Some(username) = user.username else {
            return;
        };

        let event: Box<dyn rustycog::events::event::DomainEvent + 'static> =
            DomainEvent::UserSignedUp(UserSignedUpEvent::new(
                user_id,
                email.to_string(),
                username,
                false,
                Some(email_verification.verification_token.clone()),
                Some(utils::UrlUtils::build_verification_url()),
            ))
            .into();

        if let Err(e) = self.record_or_publish_event(event).await {
            tracing::warn!("Failed to record/publish UserSignedUp event: {}", e);
        }
    }
}
