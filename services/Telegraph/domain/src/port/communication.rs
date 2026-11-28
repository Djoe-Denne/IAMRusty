//! Communication port interfaces for Telegraph service

use async_trait::async_trait;

use crate::entity::communication::EmailCommunication;
use crate::error::DomainError;

/// What the transport can establish about a reset email submission.
#[derive(Clone, Copy)]
pub enum ResetEmailOutcome {
    Accepted,
    RetryableRejection,
    PermanentRejection,
    Unknown,
}

/// Port for email communication
#[async_trait]
pub trait EmailProvider: Send + Sync {
    /// Send an email message
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] when the provider cannot send the email.
    async fn send_email(&self, email: &EmailCommunication) -> Result<String, DomainError>; // Returns provider message ID

    /// Distinguish definite rejections from failures that might follow acceptance.
    async fn submit_reset_email(&self, email: &EmailCommunication) -> ResetEmailOutcome;

    /// Verify email address format
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] when the address format is invalid.
    fn validate_email(&self, email: &str) -> Result<(), DomainError>;

    /// Check service health
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] when the email service is unreachable or unhealthy.
    async fn health_check(&self) -> Result<(), DomainError>;
}
