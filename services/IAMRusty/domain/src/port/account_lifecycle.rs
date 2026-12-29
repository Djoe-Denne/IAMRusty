//! Domain ports for account lifecycle persistence and cross-service responsibility checks (ADR 0425).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::entity::user::AccountLifecycleStatus;

/// Default grace period (days) between `pending_deletion` and definitive erasure.
pub const DEFAULT_DELETION_GRACE_DAYS: u32 = 30;
/// Minimum configurable deletion grace window (days).
pub const MIN_DELETION_GRACE_DAYS: u32 = 1;
/// Maximum configurable deletion grace window (days).
pub const MAX_DELETION_GRACE_DAYS: u32 = 365;
/// Lifetime (minutes) of a single-purpose hidden-account follow-up token.
pub const FOLLOWUP_TOKEN_TTL_MINUTES: i64 = 10;
/// Lifetime (minutes) of a passwordless lifecycle verification code.
pub const LIFECYCLE_CHALLENGE_TTL_MINUTES: i64 = 10;

/// Purpose of a single-use verified-email verification challenge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleChallengePurpose {
    Reactivate,
    FollowUp,
}

impl LifecycleChallengePurpose {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Reactivate => "reactivate",
            Self::FollowUp => "follow_up",
        }
    }
}

/// Target resource scope for a pending succession transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferScope {
    Organization,
    Project,
}

/// Eligible successor candidate returned by an owning service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuccessionCandidate {
    pub user_id: Uuid,
    pub issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_label: Option<String>,
    pub is_organization_admin: bool,
}

/// Summary of an active pending succession transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTransferSummary {
    pub transfer_id: Uuid,
    pub scope: TransferScope,
    pub resource_id: Uuid,
    pub resource_name: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub status: String,
    pub expires_at: DateTime<Utc>,
}

/// Coverage breakdown flags for one organization or project responsibility.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponsibilityCoverage {
    pub covered_by_other_admin: bool,
    pub covered_by_org_inheritance: bool,
    pub requires_direct_project_transfer: bool,
}

/// Responsibility status of one organization or project owned by Hive or Manifesto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponsibilityItem {
    pub scope: TransferScope,
    pub resource_id: Uuid,
    pub resource_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<Uuid>,
    pub archived: bool,
    pub blocking: bool,
    pub required_responsibility: String,
    #[serde(flatten)]
    pub coverage: ResponsibilityCoverage,
    pub allowed_actions: Vec<String>,
    pub eligible_successors: Vec<SuccessionCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_transfer: Option<PendingTransferSummary>,
}

/// Per-service response envelope for progressive UI display and authoritative checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ServiceResponsibilityReport {
    Ready {
        items: Vec<ResponsibilityItem>,
        blocking_count: usize,
    },
    Unavailable,
}

impl ServiceResponsibilityReport {
    #[must_use]
    pub const fn is_clear(&self) -> bool {
        matches!(
            self,
            Self::Ready {
                blocking_count: 0,
                ..
            }
        )
    }

    #[must_use]
    pub const fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable)
    }
}

/// Combined responsibility report across Hive and Manifesto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombinedResponsibilityReport {
    pub hive: ServiceResponsibilityReport,
    pub manifesto: ServiceResponsibilityReport,
    pub all_clear: bool,
}

/// Authoritative account lifecycle summary for `/api/me/lifecycle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLifecycleSummary {
    pub user_id: Uuid,
    pub status: AccountLifecycleStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspended_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletion_requested_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erasure_due_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erased_at: Option<DateTime<Utc>>,
    pub deletion_grace_days: u32,
}

/// Authenticated follow-up session issued for a `pending_deletion` hidden account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedFollowUpSession {
    pub user_id: Uuid,
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub deletion_requested_at: DateTime<Utc>,
    pub erasure_due_at: DateTime<Utc>,
}

/// Verified follow-up principal resolved strictly from `X-Account-Followup-Token`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedFollowUpSession {
    pub user_id: Uuid,
    pub deletion_requested_at: DateTime<Utc>,
    pub erasure_due_at: DateTime<Utc>,
}

/// Record returned when a single-use lifecycle email code is issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedLifecycleChallenge {
    pub user_id: Uuid,
    pub email: String,
    pub code: String,
    pub expires_at: DateTime<Utc>,
}

/// User candidate eligible for definitive erasure (`pending_deletion` and due).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueErasureAccount {
    pub user_id: Uuid,
    pub erasure_due_at: DateTime<Utc>,
}

/// Errors returned by [`AccountLifecycleStore`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccountLifecycleStoreError {
    #[error("account not found")]
    NotFound,
    #[error("invalid lifecycle state transition")]
    InvalidState,
    #[error("invalid credentials or verification proof")]
    InvalidCredentials,
    #[error("invalid or expired follow-up token")]
    InvalidFollowUpToken,
    #[error("storage unavailable")]
    Unavailable,
}

/// Errors returned by cross-service lifecycle outbound ports (Hive / Manifesto).
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum LifecyclePeerError {
    #[error("peer service unavailable")]
    Unavailable,
    #[error("transfer already effective and cannot be cancelled")]
    TransferAlreadyEffective,
    #[error("transfer not found or unauthorized")]
    NotFound,
}

/// Outbound port for querying and coordinating Hive during account lifecycle transitions.
#[async_trait]
pub trait HiveLifecycleClient: Send + Sync {
    /// Assess organization responsibilities for `user_id` under `issuer`.
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError>;

    /// List pending organization succession transfers initiated by `user_id`.
    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError>;

    /// Cancel a pending organization succession transfer during `pending_deletion` follow-up.
    async fn cancel_pending_transfer(
        &self,
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        organization_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError>;

    /// Notify Hive that `user_id` has been definitively erased (scrubs surviving transfer PII).
    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError>;
}

/// Outbound port for querying and coordinating Manifesto during account lifecycle transitions.
#[async_trait]
pub trait ManifestoLifecycleClient: Send + Sync {
    /// Assess project responsibilities for `user_id` under `issuer`.
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError>;

    /// List pending project succession transfers initiated by `user_id`.
    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError>;

    /// Cancel a pending project succession transfer during `pending_deletion` follow-up.
    async fn cancel_pending_transfer(
        &self,
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        project_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError>;

    /// Trigger STORY-016 definitive erasure and PII scrubbing in Manifesto.
    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError>;
}

/// Credentials submitted for suspended reactivation or `pending_deletion` follow-up.
pub enum LifecycleProof<'a> {
    Password {
        email: &'a str,
        password: &'a str,
        totp_code: Option<&'a str>,
    },
    EmailCode {
        email: &'a str,
        code: &'a str,
        totp_code: Option<&'a str>,
    },
}

/// Persistent IAM writer authority for account lifecycle transitions.
#[async_trait]
pub trait AccountLifecycleStore: Send + Sync {
    async fn get_summary(
        &self,
        user_id: Uuid,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError>;

    async fn suspend_account(
        &self,
        user_id: Uuid,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError>;

    async fn request_deletion(
        &self,
        user_id: Uuid,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError>;

    async fn issue_challenge(
        &self,
        email: &str,
        purpose: LifecycleChallengePurpose,
    ) -> Result<Option<IssuedLifecycleChallenge>, AccountLifecycleStoreError>;

    async fn reactivate_suspended(
        &self,
        proof: LifecycleProof<'_>,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError>;

    async fn authenticate_followup(
        &self,
        proof: LifecycleProof<'_>,
    ) -> Result<IssuedFollowUpSession, AccountLifecycleStoreError>;

    async fn verify_followup_token(
        &self,
        token: &str,
    ) -> Result<VerifiedFollowUpSession, AccountLifecycleStoreError>;

    async fn revoke_followup_token(&self, token: &str) -> Result<(), AccountLifecycleStoreError>;

    async fn cancel_pending_deletion(
        &self,
        token: &str,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError>;

    async fn list_due_erasures(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<DueErasureAccount>, AccountLifecycleStoreError>;

    async fn defer_erasure(
        &self,
        user_id: Uuid,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), AccountLifecycleStoreError>;

    async fn finalize_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<DateTime<Utc>, AccountLifecycleStoreError>;

    async fn purge_published_lifecycle_outbox(
        &self,
        now: DateTime<Utc>,
    ) -> Result<u64, AccountLifecycleStoreError>;
}
