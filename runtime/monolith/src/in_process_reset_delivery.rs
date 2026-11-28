//! In-process bridge from Telegraph's delivery port to IAM's authority.

use std::sync::Arc;

use iam_domain::port::ResetDeliveryAuthority;
use telegraph_domain::{
    port::communication::{ResetDeliveryGate, ResetEmailOutcome},
    DomainError,
};
use uuid::Uuid;

pub(crate) struct InProcessResetDeliveryGate(pub Arc<dyn ResetDeliveryAuthority>);

#[async_trait::async_trait]
impl ResetDeliveryGate for InProcessResetDeliveryGate {
    async fn claim(&self, event_id: Uuid, attempt_id: Uuid) -> Result<bool, DomainError> {
        self.0
            .claim(event_id, attempt_id)
            .await
            .map_err(|_| DomainError::infrastructure_error("reset delivery claim unavailable"))
    }

    async fn complete(
        &self,
        event_id: Uuid,
        attempt_id: Uuid,
        outcome: ResetEmailOutcome,
    ) -> Result<bool, DomainError> {
        self.0
            .complete(event_id, attempt_id, outcome)
            .await
            .map_err(|_| DomainError::infrastructure_error("reset delivery completion unavailable"))
    }
}
