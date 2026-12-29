use chrono::{DateTime, Utc};
use rustycog::events::BaseEvent;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Event published when an organization is archived.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationArchivedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub archived_by_user_id: Uuid,
    pub archived_by_issuer: String,
    pub archived_at: DateTime<Utc>,
}

/// Event published when an organization is explicitly unarchived (projects remain archived).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationUnarchivedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub unarchived_by_user_id: Uuid,
    pub unarchived_by_issuer: String,
    pub unarchived_at: DateTime<Utc>,
}

/// Event published when an organization succession transfer invitation is created (zero initiator PII).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationSuccessionTransferInvitedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominee_email: Option<String>,
    pub target_role: String,
    pub expires_at: DateTime<Utc>,
}

/// Event published when a designated nominee accepts a pending organization succession transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationSuccessionTransferAcceptedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub new_owner_user_id: Uuid,
    pub new_owner_issuer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner_user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner_issuer: Option<String>,
    pub target_role: String,
    pub accepted_at: DateTime<Utc>,
}

/// Event published when a pending organization succession transfer is cancelled before acceptance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationSuccessionTransferCancelledEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub cancelled_at: DateTime<Utc>,
}

/// Event published when a designated nominee declines a pending organization succession transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationSuccessionTransferDeclinedEvent {
    #[serde(flatten)]
    pub base: BaseEvent,
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub declined_at: DateTime<Utc>,
}

impl OrganizationArchivedEvent {
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        organization_name: String,
        archived_by_user_id: Uuid,
        archived_by_issuer: String,
        archived_at: DateTime<Utc>,
    ) -> Self {
        Self {
            base: BaseEvent::new("organization_archived".to_owned(), organization_id),
            organization_id,
            organization_name,
            archived_by_user_id,
            archived_by_issuer,
            archived_at,
        }
    }
}

impl OrganizationUnarchivedEvent {
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        organization_name: String,
        unarchived_by_user_id: Uuid,
        unarchived_by_issuer: String,
        unarchived_at: DateTime<Utc>,
    ) -> Self {
        Self {
            base: BaseEvent::new("organization_unarchived".to_owned(), organization_id),
            organization_id,
            organization_name,
            unarchived_by_user_id,
            unarchived_by_issuer,
            unarchived_at,
        }
    }
}

/// Input fields for [`OrganizationSuccessionTransferInvitedEvent`].
#[derive(Debug, Clone)]
pub struct SuccessionTransferInvitedInput {
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub nominee_email: Option<String>,
    pub target_role: String,
    pub expires_at: DateTime<Utc>,
}

/// Input fields for [`OrganizationSuccessionTransferAcceptedEvent`].
#[derive(Debug, Clone)]
pub struct SuccessionTransferAcceptedInput {
    pub transfer_id: Uuid,
    pub organization_id: Uuid,
    pub new_owner_user_id: Uuid,
    pub new_owner_issuer: String,
    pub previous_owner_user_id: Option<Uuid>,
    pub previous_owner_issuer: Option<String>,
    pub target_role: String,
    pub accepted_at: DateTime<Utc>,
}

impl OrganizationSuccessionTransferInvitedEvent {
    #[must_use]
    pub fn new(input: SuccessionTransferInvitedInput) -> Self {
        Self {
            base: BaseEvent::new(
                "organization_succession_transfer_invited".to_owned(),
                input.organization_id,
            ),
            transfer_id: input.transfer_id,
            organization_id: input.organization_id,
            organization_name: input.organization_name,
            nominee_user_id: input.nominee_user_id,
            nominee_issuer: input.nominee_issuer,
            nominee_email: input.nominee_email,
            target_role: input.target_role,
            expires_at: input.expires_at,
        }
    }
}

impl OrganizationSuccessionTransferAcceptedEvent {
    #[must_use]
    pub fn new(input: SuccessionTransferAcceptedInput) -> Self {
        Self {
            base: BaseEvent::new(
                "organization_succession_transfer_accepted".to_owned(),
                input.organization_id,
            ),
            transfer_id: input.transfer_id,
            organization_id: input.organization_id,
            new_owner_user_id: input.new_owner_user_id,
            new_owner_issuer: input.new_owner_issuer,
            previous_owner_user_id: input.previous_owner_user_id,
            previous_owner_issuer: input.previous_owner_issuer,
            target_role: input.target_role,
            accepted_at: input.accepted_at,
        }
    }
}

impl OrganizationSuccessionTransferCancelledEvent {
    #[must_use]
    pub fn new(transfer_id: Uuid, organization_id: Uuid, cancelled_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(
                "organization_succession_transfer_cancelled".to_owned(),
                organization_id,
            ),
            transfer_id,
            organization_id,
            cancelled_at,
        }
    }
}

impl OrganizationSuccessionTransferDeclinedEvent {
    #[must_use]
    pub fn new(transfer_id: Uuid, organization_id: Uuid, declined_at: DateTime<Utc>) -> Self {
        Self {
            base: BaseEvent::new(
                "organization_succession_transfer_declined".to_owned(),
                organization_id,
            ),
            transfer_id,
            organization_id,
            declined_at,
        }
    }
}
