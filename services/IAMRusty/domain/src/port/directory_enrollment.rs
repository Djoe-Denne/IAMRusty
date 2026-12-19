//! Private capability for fencing S01 after a durable Hive reservation.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Exact close intent. The successful reply echoes the committed tuple.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CloseS01 {
    pub organization_id: Uuid,
    pub enrollment_id: Uuid,
    pub intent_fingerprint: [u8; 32],
}

/// Closed IAM outcomes, without writer or workload details.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseS01Error {
    Invalid,
    Conflict,
    Unavailable,
}

/// Internal capability. Only a trusted Hive caller supplies a reservation.
#[async_trait]
pub trait DirectoryEnrollmentFence: Send + Sync {
    /// Close S01 permanently, or replay the exact durable close.
    async fn close_s01(&self, intent: CloseS01) -> Result<CloseS01, CloseS01Error>;
}
