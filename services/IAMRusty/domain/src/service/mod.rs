pub mod auth_service;
pub mod oauth_service;
pub mod password_authentication;
pub mod registration_service;
pub mod token_service;
pub mod user_service;

use crate::{
    entity::{events::PasswordResetRequestedEvent, password_reset_token::PasswordResetToken},
    error::DomainError,
};
use rustycog::events::event::DomainEvent;

/// Internal outcome of attempting to persist a reset intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordResetRequestOutcome {
    Issued,
    Suppressed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailConfirmation {
    Confirmed,
    AlreadyVerified,
    EmailNotFound,
    Expired,
    Invalid,
}

#[async_trait::async_trait]
pub trait IamOutboxUnitOfWork: Send + Sync {
    async fn record_event(&self, event: Box<dyn DomainEvent + 'static>) -> Result<(), DomainError>;

    /// Replace the digest and enqueue the matching sealed message together.
    async fn resend_verification(&self, email: &str) -> Result<(), DomainError>;

    /// Bind consumption to the current address row and record verification atomically.
    async fn confirm_email(
        &self,
        email: &str,
        digest: &str,
    ) -> Result<EmailConfirmation, DomainError>;

    /// Require the exact recipient's verified ownership and password-bearing
    /// account on the primary writer before claiming cooldown or persisting
    /// token/outbox intent. Commit all three together, or leave them unchanged.
    /// Suppression does not extend the cooldown.
    async fn issue_password_reset_email(
        &self,
        normalized_email: &str,
        token: &PasswordResetToken,
        event: PasswordResetRequestedEvent,
    ) -> Result<PasswordResetRequestOutcome, DomainError>;
}

pub use auth_service::{AuthError, AuthService, PasswordService};
pub use oauth_service::OAuthService;
pub use registration_service::{
    RegistrationService, RegistrationServiceImpl, UsernameCheckResult, UsernameValidator,
};
pub use token_service::TokenService;
pub use user_service::{UserProfile, UserService, UserServiceImpl};
