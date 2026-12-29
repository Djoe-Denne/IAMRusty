//! Project archival, unarchival, and 14-day succession transfer domain events (ADR 0425).

use chrono::{DateTime, Utc};
use rustycog::events::BaseEvent;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Event published when an archived project is explicitly unarchived (`STORY-018`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectUnarchivedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub project_id: Uuid,
    pub project_name: String,
    pub owner_type: String,
    pub owner_id: Uuid,
    pub visibility: String,
    pub unarchived_by: Uuid,
    pub unarchived_at: DateTime<Utc>,
    #[serde(default)]
    pub lifecycle_revision: i64,
}

/// Input parameters for [`ProjectUnarchivedEvent`].
#[derive(Debug, Clone)]
pub struct ProjectUnarchivedInput {
    pub project_id: Uuid,
    pub project_name: String,
    pub owner_type: String,
    pub owner_id: Uuid,
    pub visibility: String,
    pub unarchived_by: Uuid,
    pub unarchived_at: DateTime<Utc>,
    pub lifecycle_revision: i64,
}

impl ProjectUnarchivedEvent {
    #[must_use]
    pub fn new(input: ProjectUnarchivedInput) -> Self {
        Self {
            base: BaseEvent::new("project_unarchived".to_owned(), input.project_id).with_version(2),
            project_id: input.project_id,
            project_name: input.project_name,
            owner_type: input.owner_type,
            owner_id: input.owner_id,
            visibility: input.visibility,
            unarchived_by: input.unarchived_by,
            unarchived_at: input.unarchived_at,
            lifecycle_revision: input.lifecycle_revision,
        }
    }
}

/// Input parameters for [`ProjectSuccessionTransferInvitedEvent`].
#[derive(Debug, Clone)]
pub struct ProjectSuccessionTransferInvitedInput {
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub organization_id: Option<Uuid>,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub nominee_email: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// Event published when a project ownership succession transfer invitation is created (zero initiator PII).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSuccessionTransferInvitedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<Uuid>,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominee_email: Option<String>,
    pub expires_at: DateTime<Utc>,
}

impl ProjectSuccessionTransferInvitedEvent {
    #[must_use]
    pub fn new(input: ProjectSuccessionTransferInvitedInput) -> Self {
        Self {
            base: BaseEvent::new(
                "project_succession_transfer_invited".to_owned(),
                input.project_id,
            ),
            transfer_id: input.transfer_id,
            project_id: input.project_id,
            project_name: input.project_name,
            organization_id: input.organization_id,
            nominee_user_id: input.nominee_user_id,
            nominee_issuer: input.nominee_issuer,
            nominee_email: input.nominee_email,
            expires_at: input.expires_at,
        }
    }
}

/// Input parameters for [`ProjectSuccessionTransferAcceptedEvent`].
#[derive(Debug, Clone)]
pub struct ProjectSuccessionTransferAcceptedInput {
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub new_owner_user_id: Uuid,
    pub new_owner_issuer: String,
    pub previous_owner_user_id: Option<Uuid>,
    pub previous_owner_issuer: Option<String>,
    pub accepted_at: DateTime<Utc>,
}

/// Event published when a nominee accepts a pending project succession transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSuccessionTransferAcceptedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub new_owner_user_id: Uuid,
    pub new_owner_issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner_user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner_issuer: Option<String>,
    pub accepted_at: DateTime<Utc>,
}

impl ProjectSuccessionTransferAcceptedEvent {
    #[must_use]
    pub fn new(input: ProjectSuccessionTransferAcceptedInput) -> Self {
        Self {
            base: BaseEvent::new(
                "project_succession_transfer_accepted".to_owned(),
                input.project_id,
            ),
            transfer_id: input.transfer_id,
            project_id: input.project_id,
            new_owner_user_id: input.new_owner_user_id,
            new_owner_issuer: input.new_owner_issuer,
            previous_owner_user_id: input.previous_owner_user_id,
            previous_owner_issuer: input.previous_owner_issuer,
            accepted_at: input.accepted_at,
        }
    }
}

/// Event published when a pending project succession transfer is cancelled before acceptance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSuccessionTransferCancelledEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub cancelled_at: DateTime<Utc>,
}

impl ProjectSuccessionTransferCancelledEvent {
    #[must_use]
    pub fn new(transfer_id: Uuid, project_id: Uuid, cancelled_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(
                "project_succession_transfer_cancelled".to_owned(),
                project_id,
            ),
            transfer_id,
            project_id,
            cancelled_at,
        }
    }
}

/// Event published when a nominee declines a pending project succession transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSuccessionTransferDeclinedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub project_id: Uuid,
    pub declined_at: DateTime<Utc>,
}

impl ProjectSuccessionTransferDeclinedEvent {
    #[must_use]
    pub fn new(transfer_id: Uuid, project_id: Uuid, declined_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(
                "project_succession_transfer_declined".to_owned(),
                project_id,
            ),
            transfer_id,
            project_id,
            declined_at,
        }
    }
}
