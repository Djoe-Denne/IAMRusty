//! Repository port for Manifesto project archival, unarchival, succession transfers, and STORY-016 contributions (ADR 0425).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Default lifetime (days) for project succession transfer invitations (user decision A1).
pub const PROJECT_SUCCESSION_TRANSFER_EXPIRY_DAYS: i64 = 14;

/// Canonical placeholder displayed when a deleted account's message is erased (`STORY-016`).
pub const DELETED_MESSAGE_LABEL: &str = "Deleted message";

/// Canonical attribution label displayed for retained work after definitive erasure (`STORY-016`).
pub const DELETED_ACCOUNT_LABEL: &str = "Deleted account";

/// Archive reason distinguishing independent project archival from organization archive cascade (`STORY-018`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectArchiveReason {
    Independent,
    OrganizationArchive,
}

impl ProjectArchiveReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Independent => "independent",
            Self::OrganizationArchive => "organization_archive",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "independent" => Some(Self::Independent),
            "organization_archive" => Some(Self::OrganizationArchive),
            _ => None,
        }
    }
}

/// Eligible successor candidate for a project (organization admins listed first, platform-issuer only per ADR 0314 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSuccessionCandidate {
    pub user_id: Uuid,
    pub issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_label: Option<String>,
    pub is_organization_admin: bool,
}

/// Pending project succession transfer summary (zero erased-initiator PII).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPendingTransfer {
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<Uuid>,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub status: String,
    pub expires_at: DateTime<Utc>,
}

/// Responsibility status for one project where caller holds owner/admin authority (`STORY-015` / `STORY-017`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectResponsibilityItem {
    pub project_id: Uuid,
    pub project_name: String,
    pub owner_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<Uuid>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reason: Option<String>,
    pub blocking: bool,
    pub required_responsibility: String,
    pub covered_by_org_inheritance: bool,
    pub requires_direct_project_transfer: bool,
    pub allowed_actions: Vec<String>,
    pub eligible_successors: Vec<ProjectSuccessionCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_transfer: Option<ProjectPendingTransfer>,
}

/// Archived project summary returned by `GET /manifesto/api/organizations/{organization_id}/archived-projects` (`STORY-018`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivedOrgProjectItem {
    pub project_id: Uuid,
    pub project_name: String,
    pub visibility: String,
    pub archive_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<DateTime<Utc>>,
    pub eligible_for_bulk_reopen: bool,
}

/// Mode for `POST /manifesto/api/organizations/{organization_id}/projects/unarchive` (`STORY-018`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkUnarchiveMode {
    Selected,
    AllEligible,
}

/// Result of unarchiving one or more projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnarchiveProjectOutcome {
    pub project_id: Uuid,
    pub status: String,
    pub visibility: String,
}

/// Result of bulk organization project unarchival (`STORY-018`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkUnarchiveOutcome {
    pub organization_id: Uuid,
    pub unarchived_project_ids: Vec<Uuid>,
    pub skipped_independent_project_ids: Vec<Uuid>,
}

/// Result of bulk project succession nomination (`STORY-017 E4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkProjectTransferOutcome {
    pub created_transfers: Vec<ProjectPendingTransfer>,
    pub skipped_already_pending_project_ids: Vec<Uuid>,
}

/// Contribution kinds for `STORY-016` project content lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContributionKind {
    Message,
    Draft,
    Proposal,
    Incorporated,
}

impl ContributionKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Draft => "draft",
            Self::Proposal => "proposal",
            Self::Incorporated => "incorporated",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "message" => Some(Self::Message),
            "draft" => Some(Self::Draft),
            "proposal" => Some(Self::Proposal),
            "incorporated" => Some(Self::Incorporated),
            _ => None,
        }
    }
}

/// Attachment metadata on a project contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributionAttachmentView {
    pub id: Uuid,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: usize,
}

/// View of a project contribution (`STORY-016`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectContributionView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub kind: ContributionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_display_label: Option<String>,
    pub co_author_user_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
    pub deleted_placeholder: bool,
    pub anonymized: bool,
    pub attachments: Vec<ContributionAttachmentView>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incorporated_at: Option<DateTime<Utc>>,
}

/// Input to create a new project contribution (`STORY-016`).
#[derive(Debug, Clone)]
pub struct CreateContributionInput {
    pub project_id: Uuid,
    pub kind: ContributionKind,
    pub parent_id: Option<Uuid>,
    pub author_user_id: Uuid,
    pub author_issuer: String,
    pub author_display_label: Option<String>,
    pub co_author_user_ids: Vec<Uuid>,
    pub title: Option<String>,
    pub body: String,
    pub attachments: Vec<CreateContributionAttachmentInput>,
}

/// Attachment payload for creating a contribution.
#[derive(Debug, Clone)]
pub struct CreateContributionAttachmentInput {
    pub file_name: String,
    pub content_type: String,
    pub content_bytes: Vec<u8>,
}

/// Input for creating a single 14-day project succession transfer invitation.
#[derive(Debug, Clone)]
pub struct CreateProjectSuccessionTransferInput {
    pub project_id: Uuid,
    pub initiator_user_id: Uuid,
    pub initiator_issuer: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub nominee_email: Option<String>,
}

/// Author ledger entry for encrypted `private-content` materials (`STORY-016`).
#[derive(Debug, Clone)]
pub struct PrivateMaterialAuthorEntry {
    pub record_id: Uuid,
    pub organization_id: Uuid,
    pub project_id: Uuid,
    pub revision: i64,
    pub kind: String,
    pub parent_record_id: Option<Uuid>,
    pub author_user_id: Uuid,
    pub author_issuer: String,
}

/// Custody purge target returned by `apply_account_erasure` so Manifesto can purge Hive custody records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustodyPurgeBatch {
    pub organization_id: Uuid,
    pub project_id: Uuid,
    pub revision: i64,
    pub record_ids: Vec<Uuid>,
}

/// Errors for Manifesto project lifecycle, archival, transfer, and contribution operations.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ProjectLifecycleError {
    #[error("project, transfer, or contribution not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("invalid lifecycle request: {0}")]
    InvalidInput(String),
    #[error("parent organization is archived; unarchive the organization first")]
    ParentOrganizationArchived,
    #[error("step-up verification required for reopening public project")]
    PublicReopenRequiresStepUp,
    #[error("transfer already effective and cannot be cancelled")]
    TransferAlreadyEffective,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("storage unavailable")]
    Unavailable,
}

/// Repository port for Manifesto project responsibilities, archival, transfers, and `STORY-016` content erasure.
#[async_trait]
pub trait ProjectLifecycleRepository: Send + Sync {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
        org_admins_by_org: &std::collections::BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
    ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError>;

    async fn list_user_organization_ids(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<Uuid>, ProjectLifecycleError>;

    async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError>;

    async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError>;

    async fn create_succession_transfer(
        &self,
        input: CreateProjectSuccessionTransferInput,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError>;

    async fn create_bulk_succession_transfers(
        &self,
        project_ids: &[Uuid],
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
        nominee_email: Option<&str>,
    ) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError>;

    async fn cancel_succession_transfer(
        &self,
        project_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), ProjectLifecycleError>;

    async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError>;

    async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), ProjectLifecycleError>;

    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, ProjectLifecycleError>;

    async fn list_archived_org_projects(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError>;

    async fn project_unarchive_meta(
        &self,
        project_id: Uuid,
    ) -> Result<Option<(String, Option<Uuid>, String)>, ProjectLifecycleError>;

    async fn unarchive_project(
        &self,
        project_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError>;

    async fn unarchive_organization_projects(
        &self,
        organization_id: Uuid,
        mode: BulkUnarchiveMode,
        selected_project_ids: &[Uuid],
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError>;

    async fn list_contributions(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError>;

    async fn create_contribution(
        &self,
        input: CreateContributionInput,
    ) -> Result<ProjectContributionView, ProjectLifecycleError>;

    async fn incorporate_contribution(
        &self,
        project_id: Uuid,
        contribution_id: Uuid,
    ) -> Result<ProjectContributionView, ProjectLifecycleError>;

    async fn record_private_material_authors(
        &self,
        entries: &[PrivateMaterialAuthorEntry],
    ) -> Result<(), ProjectLifecycleError>;

    async fn is_private_material_erased(
        &self,
        project_id: Uuid,
        record_id: Uuid,
    ) -> Result<bool, ProjectLifecycleError>;

    async fn list_unerased_private_materials(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<CustodyPurgeBatch>, ProjectLifecycleError>;

    async fn mark_private_materials_erased(
        &self,
        organization_id: Uuid,
        project_id: Uuid,
        record_ids: &[Uuid],
    ) -> Result<(), ProjectLifecycleError>;

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ProjectLifecycleError>;
}

#[cfg(test)]
mod tests {
    use super::{ContributionKind, ProjectArchiveReason};

    #[test]
    fn archive_reason_and_contribution_kind_round_trip_canonical_strings() {
        for (variant, raw) in [
            (ProjectArchiveReason::Independent, "independent"),
            (
                ProjectArchiveReason::OrganizationArchive,
                "organization_archive",
            ),
        ] {
            assert_eq!(variant.as_str(), raw);
            assert_eq!(ProjectArchiveReason::parse(raw), Some(variant));
        }
        assert_eq!(ProjectArchiveReason::parse("other"), None);

        for (variant, raw) in [
            (ContributionKind::Message, "message"),
            (ContributionKind::Draft, "draft"),
            (ContributionKind::Proposal, "proposal"),
            (ContributionKind::Incorporated, "incorporated"),
        ] {
            assert_eq!(variant.as_str(), raw);
            assert_eq!(ContributionKind::parse(raw), Some(variant));
        }
        assert_eq!(ContributionKind::parse("unknown"), None);
    }
}
