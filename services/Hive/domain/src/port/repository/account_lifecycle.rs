//! Repository port for Hive organization archival, responsibilities, and 14-day succession transfers (ADR 0425).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default lifetime (days) for organization succession transfer invitations (user decision A1).
pub const SUCCESSION_TRANSFER_EXPIRY_DAYS: i64 = 14;

/// Target role transferred by an organization succession invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrgTransferRole {
    Owner,
    Admin,
}

impl OrgTransferRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }
}

/// Eligible successor candidate inside an organization (admins first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgSuccessionCandidate {
    pub user_id: Uuid,
    pub issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_label: Option<String>,
    pub is_organization_admin: bool,
}

/// Pending organization succession transfer summary (zero erased-initiator PII).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgPendingTransfer {
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub target_role: OrgTransferRole,
    pub status: String,
    pub expires_at: DateTime<Utc>,
}

/// Responsibility status for one organization owned/administered by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgResponsibilityItem {
    pub organization_id: Uuid,
    pub organization_name: String,
    pub archived: bool,
    pub blocking: bool,
    pub required_responsibility: String,
    pub covered_by_other_admin: bool,
    pub allowed_actions: Vec<String>,
    pub eligible_successors: Vec<OrgSuccessionCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_transfer: Option<OrgPendingTransfer>,
}

/// Result of archiving an organization including cascade-disabled project IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgArchiveOutcome {
    pub organization_id: Uuid,
    pub archived_at: DateTime<Utc>,
    pub disabled_project_ids: Vec<Uuid>,
}

/// Result of explicitly unarchiving an organization (projects are never reopened automatically).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgUnarchiveOutcome {
    pub organization_id: Uuid,
    pub archived: bool,
    pub projects_reopened_automatically: bool,
}

/// Input parameters for creating a 14-day organization succession transfer invitation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateOrgSuccessionTransferInput {
    pub organization_id: Uuid,
    pub initiator_user_id: Uuid,
    pub initiator_issuer: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub nominee_email: Option<String>,
    pub target_role: OrgTransferRole,
}

/// Errors for Hive organization lifecycle operations.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum OrgLifecycleError {
    #[error("organization or transfer not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("invalid lifecycle request: {0}")]
    InvalidInput(String),
    #[error("transfer already effective and cannot be cancelled")]
    TransferAlreadyEffective,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("downstream project archive cascade unavailable")]
    CascadeUnavailable,
    #[error("storage unavailable")]
    Unavailable,
}

/// Writer/reader repository port for Hive organization lifecycle, archival, and succession transfers.
#[async_trait]
pub trait OrganizationLifecycleRepository: Send + Sync {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgResponsibilityItem>, OrgLifecycleError>;

    async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError>;

    async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError>;

    async fn organization_exists(&self, organization_id: Uuid) -> Result<bool, OrgLifecycleError>;

    async fn archive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<DateTime<Utc>, OrgLifecycleError>;

    async fn unarchive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<(), OrgLifecycleError>;

    async fn create_succession_transfer(
        &self,
        input: CreateOrgSuccessionTransferInput,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError>;

    async fn cancel_succession_transfer(
        &self,
        organization_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), OrgLifecycleError>;

    async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError>;

    async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), OrgLifecycleError>;

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), OrgLifecycleError>;

    async fn is_organization_archived(
        &self,
        organization_id: Uuid,
    ) -> Result<bool, OrgLifecycleError>;

    async fn list_active_admins(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError>;
}
