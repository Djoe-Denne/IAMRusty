//! Durable Hive reservation before the independently committed IAM fence.

use async_trait::async_trait;
use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Stable business rule for attempts to delete a pending organization.
pub const PENDING_DELETION_RULE: &str = "directory_enrollment_pending";

/// Exact intent selected by an admitted caller. The profile and binding are
/// approved references, not source data or authority carried in a browser body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnrollmentRequest {
    pub organization_id: Uuid,
    pub enrollment_id: Uuid,
    pub profile_id: Uuid,
    pub binding_id: Uuid,
    /// Compare-and-set revision for the first `WorkConnect` claim. Must be zero.
    pub expected_revision: u64,
}

/// Echo received from the trusted IAM peer after its writer commits the fence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IamFenceAcknowledgement {
    pub organization_id: Uuid,
    pub enrollment_id: Uuid,
    pub intent_fingerprint: [u8; 32],
}

/// Both phases are Pending from an organization's point of view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnrollmentPhase {
    Reserved,
    IamFenced,
}

/// Stable identity for retrying the private close, with the current phase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnrollmentReceipt {
    pub fence: IamFenceAcknowledgement,
    pub phase: EnrollmentPhase,
}

/// Closed writer outcomes; never contains persisted actor or profile details.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EnrollmentError {
    #[error("directory enrollment denied")]
    Denied,
    #[error("directory enrollment intent conflict")]
    Conflict,
    #[error("directory enrollment writer unavailable")]
    Unavailable,
}

/// Hive-only enrollment state. This port does not authenticate browser or
/// workload traffic, obtain an `OpenFGA` decision, or talk to another service.
#[async_trait]
pub trait DirectoryEnrollmentRepository: Send + Sync {
    /// Reserve after fresh exact-organization browser admission and approval
    /// of the referenced profile/binding. The writer also verifies the active
    /// issuer-qualified admin grant. Exact retries require current admission.
    async fn reserve_enrollment(
        &self,
        actor: &PrincipalRef,
        request: EnrollmentRequest,
    ) -> Result<EnrollmentReceipt, EnrollmentError>;

    /// Internal exact lookup of an already committed Pending reservation.
    async fn pending_enrollment(
        &self,
        expected: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError>;

    /// Internal reconciliation only. Recover the exact close request without
    /// relying on the original browser response or the initiating admin's grant.
    async fn pending_iam_fence(
        &self,
        organization: Uuid,
    ) -> Result<Option<IamFenceAcknowledgement>, EnrollmentError>;

    /// Internal trusted path only. Persist a verified IAM echo of the exact
    /// reservation, even when the initiating administrator can no longer act.
    async fn acknowledge_iam_fence(
        &self,
        ack: IamFenceAcknowledgement,
    ) -> Result<EnrollmentReceipt, EnrollmentError>;
}
