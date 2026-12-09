//! Login use case module for email/password authentication

use async_trait::async_trait;
use iam_domain::error::DomainError;
use iam_domain::port::{
    repository::{
        EmailVerificationRepository, IdentityRepository, UserEmailRepository, UserRepository,
    },
    service::{AuthTokenService, RegistrationTokenService},
    totp::{TotpEnrollment, TotpError, TotpStatus},
};
use iam_domain::service::auth_service::{AuthError, AuthService};
use iam_domain::service::password_authentication::PreparedPasswordAuthentication;
use rustycog::events::event::EventPublisher;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

// Re-export types for command handlers
pub use iam_domain::service::auth_service::{
    LoginRequest, LoginResponse, PasswordService, ResendVerificationEmailRequest,
    ResendVerificationEmailResponse, SignupRequest, SignupResponse, VerifyEmailRequest,
    VerifyEmailResponse,
};

/// Login use case errors for email/password authentication
#[derive(Debug, Error)]
pub enum LoginError {
    #[error("User already exists")]
    UserAlreadyExists,

    #[error("User not found")]
    UserNotFound,

    #[error("Invalid credentials")]
    InvalidCredentials,

    /// Browser-only pending stage; legacy login still returns its own continuation.
    #[error("Registration incomplete")]
    RegistrationIncomplete,

    #[error(transparent)]
    Totp(TotpError),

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

    #[error("Authentication service error: {0}")]
    AuthServiceError(String),
}

impl From<AuthError> for LoginError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::UserAlreadyExists => Self::UserAlreadyExists,
            AuthError::UserNotFound => Self::UserNotFound,
            AuthError::InvalidCredentials => Self::InvalidCredentials,
            AuthError::RegistrationIncomplete => Self::RegistrationIncomplete,
            AuthError::Totp(error) => Self::Totp(error),
            AuthError::WeakPassword => Self::WeakPassword,
            AuthError::InvalidEmail => Self::InvalidEmail,
            AuthError::EmailNotVerified => Self::EmailNotVerified,
            AuthError::EmailNotFound => Self::EmailNotFound,
            AuthError::EmailAlreadyVerified => Self::EmailAlreadyVerified,
            AuthError::InvalidVerificationToken => Self::InvalidVerificationToken,
            AuthError::VerificationTokenExpired => Self::VerificationTokenExpired,
            _ => Self::AuthServiceError(error.to_string()),
        }
    }
}

/// Login use case trait for email/password authentication
#[async_trait]
pub trait LoginUseCase: Send + Sync {
    async fn signup(&self, request: SignupRequest) -> Result<SignupResponse, LoginError>;
    async fn login(&self, request: LoginRequest) -> Result<LoginResponse, LoginError>;
    /// Token-free browser preparation; alternate implementations fail closed.
    async fn prepare_browser_password(
        &self,
        _email: &str,
        _password: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        Err(LoginError::AuthServiceError(
            "Browser authentication is unavailable".into(),
        ))
    }
    async fn prepare_browser_password_factor(
        &self,
        _snapshot: &PreparedPasswordAuthentication,
        _code: Option<&str>,
    ) -> Result<iam_domain::port::totp::PasswordFactorProof, TotpError> {
        Err(TotpError::Unavailable)
    }
    async fn publish_browser_password_login(&self, _user_id: Uuid, _email: String) {}

    async fn totp_status(&self, user_id: Uuid) -> Result<TotpStatus, TotpError>;

    async fn begin_totp(&self, user_id: Uuid) -> Result<TotpEnrollment, TotpError>;
    async fn confirm_totp(
        &self,
        user_id: Uuid,
        id: Uuid,
        current_password: &str,
        code: &str,
    ) -> Result<(), TotpError>;
    async fn cancel_totp(&self, user_id: Uuid, id: Uuid) -> Result<(), TotpError>;
    async fn verify_email(
        &self,
        request: VerifyEmailRequest,
    ) -> Result<VerifyEmailResponse, LoginError>;
    async fn resend_verification_email(
        &self,
        request: ResendVerificationEmailRequest,
    ) -> Result<ResendVerificationEmailResponse, LoginError>;
}

/// Implementation of the login use case for email/password authentication
pub struct LoginUseCaseImpl<UR, UER, EVR, PS, TS, RTS, EP>
where
    UR: UserRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    PS: PasswordService,
    TS: AuthTokenService,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    auth_service: Arc<AuthService<UR, UER, EVR, PS, TS, RTS, EP>>,
    identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
    platform_issuer: String,
}

impl<UR, UER, EVR, PS, TS, RTS, EP> LoginUseCaseImpl<UR, UER, EVR, PS, TS, RTS, EP>
where
    UR: UserRepository,
    UER: UserEmailRepository,
    EVR: EmailVerificationRepository,
    PS: PasswordService,
    TS: AuthTokenService,
    RTS: RegistrationTokenService,
    EP: EventPublisher<DomainError>,
{
    #[must_use]
    pub fn new(
        auth_service: Arc<AuthService<UR, UER, EVR, PS, TS, RTS, EP>>,
        identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
        platform_issuer: impl Into<String>,
    ) -> Self {
        Self {
            auth_service,
            identity_repo,
            platform_issuer: platform_issuer.into(),
        }
    }
}

#[async_trait]
impl<UR, UER, EVR, PS, TS, RTS, EP> LoginUseCase for LoginUseCaseImpl<UR, UER, EVR, PS, TS, RTS, EP>
where
    UR: UserRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    EVR: EmailVerificationRepository + Send + Sync,
    PS: PasswordService + Send + Sync,
    TS: AuthTokenService + Send + Sync,
    RTS: RegistrationTokenService + Send + Sync,
    EP: EventPublisher<DomainError> + Send + Sync,
{
    async fn signup(&self, request: SignupRequest) -> Result<SignupResponse, LoginError> {
        self.auth_service.signup(request).await.map_err(Into::into)
    }

    async fn login(&self, request: LoginRequest) -> Result<LoginResponse, LoginError> {
        let response = self.auth_service.login(request).await?;
        if let LoginResponse::Success { user, .. } = &response {
            self.identity_repo
                .ensure_platform_identity(user.id, &self.platform_issuer)
                .await
                .map_err(|e| LoginError::AuthServiceError(e.to_string()))?;
        }
        Ok(response)
    }

    async fn totp_status(&self, user_id: Uuid) -> Result<TotpStatus, TotpError> {
        self.auth_service.totp_status(user_id).await
    }

    async fn begin_totp(&self, user_id: Uuid) -> Result<TotpEnrollment, TotpError> {
        self.auth_service.begin_totp(user_id).await
    }

    async fn prepare_browser_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<PreparedPasswordAuthentication, LoginError> {
        self.auth_service
            .prepare_browser_password(email, password)
            .await
            .map_err(Into::into)
    }

    async fn prepare_browser_password_factor(
        &self,
        snapshot: &PreparedPasswordAuthentication,
        code: Option<&str>,
    ) -> Result<iam_domain::port::totp::PasswordFactorProof, TotpError> {
        self.auth_service
            .prepare_browser_password_factor(snapshot, code)
            .await
    }

    async fn publish_browser_password_login(&self, user_id: Uuid, email: String) {
        self.auth_service
            .publish_password_login(user_id, email)
            .await;
    }

    async fn confirm_totp(
        &self,
        user_id: Uuid,
        id: Uuid,
        current_password: &str,
        code: &str,
    ) -> Result<(), TotpError> {
        self.auth_service
            .confirm_totp(user_id, id, current_password, code)
            .await
    }

    async fn cancel_totp(&self, user_id: Uuid, id: Uuid) -> Result<(), TotpError> {
        self.auth_service.cancel_totp(user_id, id).await
    }

    async fn verify_email(
        &self,
        request: VerifyEmailRequest,
    ) -> Result<VerifyEmailResponse, LoginError> {
        self.auth_service
            .verify_email(request)
            .await
            .map_err(Into::into)
    }

    async fn resend_verification_email(
        &self,
        request: ResendVerificationEmailRequest,
    ) -> Result<ResendVerificationEmailResponse, LoginError> {
        self.auth_service
            .resend_verification_email(request)
            .await
            .map_err(Into::into)
    }
}
