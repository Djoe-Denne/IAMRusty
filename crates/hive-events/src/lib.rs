//! Hive Domain Events
//!
//! This crate contains all domain events for the Hive organization management service.
//! Events are used for inter-service communication, particularly with the Telegraph
//! notification service.

pub mod external_link;
pub mod invitation;
pub mod lifecycle;
pub mod member;
pub mod organization;
pub mod role;
pub mod sync;

pub use external_link::*;
pub use invitation::*;
pub use lifecycle::{
    OrganizationArchivedEvent, OrganizationSuccessionTransferAcceptedEvent,
    OrganizationSuccessionTransferCancelledEvent, OrganizationSuccessionTransferDeclinedEvent,
    OrganizationSuccessionTransferInvitedEvent, OrganizationUnarchivedEvent,
    SuccessionTransferAcceptedInput, SuccessionTransferInvitedInput,
};
pub use member::*;
pub use organization::*;
pub use role::*;
pub use sync::*;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

use rustycog::core::error::ServiceError;
use rustycog::events::DomainEvent;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event_type", content = "data")]
pub enum HiveDomainEvent {
    #[serde(rename = "organization_created")]
    OrganizationCreated(OrganizationCreatedEvent),
    #[serde(rename = "organization_updated")]
    OrganizationUpdated(OrganizationUpdatedEvent),
    #[serde(rename = "organization_deleted")]
    OrganizationDeleted(OrganizationDeletedEvent),
    #[serde(rename = "member_invited")]
    MemberInvited(MemberInvitedEvent),
    #[serde(rename = "member_joined")]
    MemberJoined(MemberJoinedEvent),
    #[serde(rename = "member_removed")]
    MemberRemoved(MemberRemovedEvent),
    #[serde(rename = "member_roles_updated")]
    MemberRolesUpdated(MemberRolesUpdatedEvent),
    #[serde(rename = "invitation_created")]
    InvitationCreated(InvitationCreatedEvent),
    #[serde(rename = "invitation_accepted")]
    InvitationAccepted(InvitationAcceptedEvent),
    #[serde(rename = "invitation_expired")]
    InvitationExpired(InvitationExpiredEvent),
    #[serde(rename = "external_link_created")]
    ExternalLinkCreated(ExternalLinkCreatedEvent),
    #[serde(rename = "sync_job_started")]
    SyncJobStarted(SyncJobStartedEvent),
    #[serde(rename = "sync_job_completed")]
    SyncJobCompleted(SyncJobCompletedEvent),
    #[serde(rename = "organization_archived")]
    OrganizationArchived(OrganizationArchivedEvent),
    #[serde(rename = "organization_unarchived")]
    OrganizationUnarchived(OrganizationUnarchivedEvent),
    #[serde(rename = "organization_succession_transfer_invited")]
    OrganizationSuccessionTransferInvited(OrganizationSuccessionTransferInvitedEvent),
    #[serde(rename = "organization_succession_transfer_accepted")]
    OrganizationSuccessionTransferAccepted(OrganizationSuccessionTransferAcceptedEvent),
    #[serde(rename = "organization_succession_transfer_cancelled")]
    OrganizationSuccessionTransferCancelled(OrganizationSuccessionTransferCancelledEvent),
    #[serde(rename = "organization_succession_transfer_declined")]
    OrganizationSuccessionTransferDeclined(OrganizationSuccessionTransferDeclinedEvent),
}

impl HiveDomainEvent {
    const fn base(&self) -> &rustycog::events::BaseEvent {
        match self {
            Self::OrganizationCreated(e) => &e.base,
            Self::OrganizationUpdated(e) => &e.base,
            Self::OrganizationDeleted(e) => &e.base,
            Self::MemberInvited(e) => &e.base,
            Self::MemberJoined(e) => &e.base,
            Self::MemberRemoved(e) => &e.base,
            Self::MemberRolesUpdated(e) => &e.base,
            Self::InvitationCreated(e) => &e.base,
            Self::InvitationAccepted(e) => &e.base,
            Self::InvitationExpired(e) => &e.base,
            Self::ExternalLinkCreated(e) => &e.base,
            Self::SyncJobStarted(e) => &e.base,
            Self::SyncJobCompleted(e) => &e.base,
            Self::OrganizationArchived(e) => &e.base,
            Self::OrganizationUnarchived(e) => &e.base,
            Self::OrganizationSuccessionTransferInvited(e) => &e.base,
            Self::OrganizationSuccessionTransferAccepted(e) => &e.base,
            Self::OrganizationSuccessionTransferCancelled(e) => &e.base,
            Self::OrganizationSuccessionTransferDeclined(e) => &e.base,
        }
    }
}

impl DomainEvent for HiveDomainEvent {
    fn event_type(&self) -> &str {
        self.base().event_type.as_str()
    }

    fn event_id(&self) -> Uuid {
        self.base().event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.base().aggregate_id
    }

    fn occurred_at(&self) -> DateTime<Utc> {
        self.base().occurred_at
    }

    fn version(&self) -> u32 {
        self.base().version
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|e| ServiceError::internal(format!("Failed to serialize event: {e}")))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base().metadata.clone()
    }
}

impl From<HiveDomainEvent> for Box<dyn DomainEvent + 'static> {
    fn from(event: HiveDomainEvent) -> Self {
        Box::new(event)
    }
}
