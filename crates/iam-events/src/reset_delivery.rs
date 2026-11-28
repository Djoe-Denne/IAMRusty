//! Internal IAM/Telegraph protocol for password reset delivery.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const RESET_DELIVERY_TOKEN_HEADER: &str = "x-iam-reset-delivery-token";
pub const RESET_DELIVERY_CLAIM_PATH: &str = "/internal/password-reset-delivery/claim";
pub const RESET_DELIVERY_COMPLETE_PATH: &str = "/internal/password-reset-delivery/complete";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResetDeliveryClaim {
    pub event_id: Uuid,
    pub attempt_id: Uuid,
}

/// What the relay interaction established about submission.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetDeliveryOutcome {
    Accepted,
    RetryableRejection,
    PermanentRejection,
    Unknown,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResetDeliveryCompletion {
    pub event_id: Uuid,
    pub attempt_id: Uuid,
    pub outcome: ResetDeliveryOutcome,
}

#[derive(Deserialize, Serialize)]
pub struct ResetDeliveryGrant {
    pub granted: bool,
}

#[derive(Deserialize, Serialize)]
pub struct ResetDeliveryResult {
    pub retry: bool,
}
