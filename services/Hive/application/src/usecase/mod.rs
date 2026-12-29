pub mod account_lifecycle;
pub mod directory_enrollment;
pub mod directory_policy;
pub mod external_link;
pub mod invitation;
pub mod member;
pub mod organization;
pub mod rbac;
pub mod role;
pub mod sync_job;

use crate::ApplicationError;
use hive_domain::{ExternalLink, Organization, OrganizationMember, RolePermission, SyncJob};
use rustycog::events::DomainEvent;
use uuid::Uuid;

#[async_trait::async_trait]
pub trait HiveOutboxUnitOfWork: Send + Sync {
    /// Persist a new organization (roles + owner) and its outbox event in one write transaction.
    async fn create_organization(
        &self,
        organization: Organization,
        issuer: String,
        protection: hive_domain::port::custody::Selection,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<Organization, ApplicationError>;

    async fn update_organization(
        &self,
        organization: Organization,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<Organization, ApplicationError>;

    async fn delete_organization(
        &self,
        organization_id: Uuid,
        event: hive_events::OrganizationDeletedEvent,
    ) -> Result<(), ApplicationError>;

    async fn delete_organization_as_actor(
        &self,
        organization_id: Uuid,
        _actor: (Uuid, &str),
        event: hive_events::OrganizationDeletedEvent,
    ) -> Result<(), ApplicationError> {
        self.delete_organization(organization_id, event).await
    }

    async fn add_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError>;

    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError>;

    async fn remove_member_as_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        _actor: (Uuid, &str),
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        self.remove_member(organization_id, user_id, issuer, event)
            .await
    }

    /// Replace all member grants and record the event in one writer transaction.
    async fn replace_member_roles(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError>;

    async fn replace_member_roles_as_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        _actor: (Uuid, &str),
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError> {
        self.replace_member_roles(organization_id, user_id, issuer, roles, event)
            .await
    }

    /// Atomically mark a pending invitation accepted, persist the resulting
    /// membership and grants, and record `MemberJoined` + `InvitationAccepted`
    /// in one writer transaction.
    async fn accept_invitation(
        &self,
        token: &str,
        user_id: Uuid,
        issuer: &str,
        directory: &dyn hive_domain::port::directory::DirectoryAdmission,
        addresses: &dyn hive_domain::port::invitation::VerifiedAddress,
    ) -> Result<OrganizationMember, ApplicationError>;

    async fn save_external_link(
        &self,
        link: ExternalLink,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<ExternalLink, ApplicationError>;

    async fn save_sync_job(
        &self,
        job: SyncJob,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<SyncJob, ApplicationError>;

    /// Isolated outbox insert (tests / dispatcher). Prefer the persist methods.
    async fn record_event(
        &self,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError>;
}

// Re-export all use case traits for convenience
pub use external_link::{ExternalLinkUseCase, ExternalLinkUseCaseImpl};
pub use invitation::{InvitationUseCase, InvitationUseCaseImpl};
pub use member::{MemberUseCase, MemberUseCaseImpl};
pub use organization::{OrganizationUseCase, OrganizationUseCaseImpl};
pub use role::{RoleUseCase, RoleUseCaseImpl};
pub use sync_job::{SyncJobUseCase, SyncJobUseCaseImpl};
