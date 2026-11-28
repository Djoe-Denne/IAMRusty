//! Event-scoped authority for password reset SMTP reservations.

use async_trait::async_trait;
use uuid::Uuid;

use crate::{entity::events::reset_delivery::ResetDeliveryOutcome, error::DomainError};

#[async_trait]
pub trait ResetDeliveryAuthority: Send + Sync {
    /// Reserve one submission attempt for an IAM-registered event.
    ///
    /// # Errors
    ///
    /// Returns an opaque error if the writer cannot decide durably.
    async fn claim(&self, event_id: Uuid, attempt_id: Uuid) -> Result<bool, DomainError>;

    /// Consume the current reservation and report whether the event may retry.
    ///
    /// # Errors
    ///
    /// Returns an opaque error if the writer cannot record the result durably.
    async fn complete(
        &self,
        event_id: Uuid,
        attempt_id: Uuid,
        outcome: ResetDeliveryOutcome,
    ) -> Result<bool, DomainError>;
}
