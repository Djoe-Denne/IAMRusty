//! Communication port interfaces for Telegraph service

use async_trait::async_trait;
use uuid::Uuid;

use crate::entity::communication::EmailCommunication;
use crate::error::DomainError;

pub use iam_events::reset_delivery::ResetDeliveryOutcome as ResetEmailOutcome;

/// Access to the authoritative reset-delivery state from Telegraph.
#[async_trait]
pub trait ResetDeliveryGate: Send + Sync {
    /// Request permission to begin this one submission attempt.
    ///
    /// # Errors
    /// Returns an error if the authority cannot confirm a committed decision.
    async fn claim(&self, event_id: Uuid, attempt_id: Uuid) -> Result<bool, DomainError>;

    /// Record the observed outcome; `true` permits bounded broker redelivery.
    ///
    /// # Errors
    /// Returns an error if the authority cannot confirm a committed outcome.
    async fn complete(
        &self,
        event_id: Uuid,
        attempt_id: Uuid,
        outcome: ResetEmailOutcome,
    ) -> Result<bool, DomainError>;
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
