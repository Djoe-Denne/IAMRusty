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

/// Exact organization, enrollment, login authority and authenticated account.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkLookup {
    /// Organization in the durable latch.
    pub organization_id: Uuid,
    /// Exact enrollment operation.
    pub enrollment_id: Uuid,
    /// Immutable connection supplied by the approved directory catalogue.
    pub connection_id: Uuid,
    /// Exact issuer pinned when the work registration was created.
    pub provider_issuer: String,
    /// Authenticated principal issuer.
    pub issuer: String,
    /// Authenticated principal subject.
    pub subject: Uuid,
}

impl LinkLookup {
    /// Validate the complete scope before dispatch and at the writer boundary.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        ![
            self.organization_id,
            self.enrollment_id,
            self.connection_id,
            self.subject,
        ]
        .iter()
        .any(Uuid::is_nil)
            && (1..=256).contains(&self.issuer.len())
            && self.issuer.trim() == self.issuer
            && (1..=1024).contains(&self.provider_issuer.len())
            && self.provider_issuer.trim() == self.provider_issuer
    }
}

/// Private evidence for one explicitly confirmed work link.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkEvidence {
    /// Opaque digest for exact provider subject matching only.
    pub subject_digest: String,
    /// Immutable identity of this link incarnation.
    pub revision: i32,
}

/// Internal capability. Only a trusted Hive caller supplies a reservation.
#[async_trait]
pub trait DirectoryEnrollmentFence: Send + Sync {
    /// Close S01 permanently, or replay the exact durable close.
    async fn close_s01(&self, intent: CloseS01) -> Result<CloseS01, CloseS01Error>;

    /// Read a current explicit link only under a committed enrollment.
    async fn confirmed_link(
        &self,
        lookup: LinkLookup,
    ) -> Result<Option<LinkEvidence>, CloseS01Error>;
}
