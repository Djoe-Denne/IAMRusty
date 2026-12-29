use async_trait::async_trait;
use uuid::Uuid;

use crate::entity::{
    permission::PermissionLevel, ExternalLink, ExternalProvider, InvitationStatus, MemberStatus,
    Organization, OrganizationInvitation, OrganizationMember, OrganizationMemberRolePermission,
    Permission, Resource, RolePermission, SyncJob, SyncJobStatus,
};
use rustycog::core::error::DomainError;

pub mod account_lifecycle;
pub mod directory_enrollment;

/// One current, issuer-qualified decision on the authoritative writer.
#[async_trait]
pub trait WorkAdministrationRepository: Send + Sync {
    async fn local_admin(
        &self,
        organization: Uuid,
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<bool, DomainError>;
}

/// Read operations for Organization entities
#[async_trait]
pub trait OrganizationReadRepository: Send + Sync {
    /// Find organization by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Organization>, DomainError>;

    /// Find organization by slug
    #[must_use = "await the future"]
    async fn find_by_slug(&self, slug: &str) -> Result<Option<Organization>, DomainError>;

    /// Find organizations by owner user ID
    #[must_use = "await the future"]
    async fn find_by_owner(&self, owner_user_id: &Uuid) -> Result<Vec<Organization>, DomainError>;

    /// Find organizations where user has any role
    #[must_use = "await the future"]
    async fn find_by_user_membership(
        &self,
        user_id: &Uuid,
        issuer: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError>;

    /// Search organizations by name
    #[must_use = "await the future"]
    async fn search_by_name(
        &self,
        principal: Option<rustycog::permission::PrincipalRef>,
        name_pattern: &str,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<Organization>, DomainError>;

    /// Count total organizations
    #[must_use = "await the future"]
    async fn count(&self) -> Result<i64, DomainError>;
}

/// Write operations for Organization entities
#[async_trait]
pub trait OrganizationWriteRepository: Send + Sync {
    /// Check if organization exists by slug
    #[must_use = "await the future"]
    async fn exists_by_slug(&self, slug: &str) -> Result<bool, DomainError>;

    /// Save organization (create or update)
    #[must_use = "await the future"]
    async fn save(&self, organization: &Organization) -> Result<Organization, DomainError>;

    /// Delete organization by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;
}

/// Combined Organization repository
#[async_trait]
pub trait OrganizationRepository:
    Send + Sync + OrganizationReadRepository + OrganizationWriteRepository
{
}

/// Read operations for `OrganizationMember` entities
#[async_trait]
pub trait OrganizationMemberReadRepository: Send + Sync {
    /// Find member by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationMember>, DomainError>;

    /// Find member by organization, issuer, and user ID
    #[must_use = "await the future"]
    async fn find_by_organization_issuer_and_user(
        &self,
        organization_id: &Uuid,
        issuer: &str,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError>;

    /// Find member by organization and user ID
    #[must_use = "await the future"]
    async fn find_by_organization_and_user(
        &self,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError>;

    /// Find all members of an organization
    #[must_use = "await the future"]
    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError>;

    /// Find all organizations a user is a member of
    #[must_use = "await the future"]
    async fn find_by_user(&self, user_id: &Uuid) -> Result<Vec<OrganizationMember>, DomainError>;

    /// Find members by status in an organization
    #[must_use = "await the future"]
    async fn find_by_organization_and_status(
        &self,
        organization_id: &Uuid,
        status: &MemberStatus,
    ) -> Result<Vec<OrganizationMember>, DomainError>;

    /// Count members in organization
    #[must_use = "await the future"]
    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError>;

    /// Count active members in organization
    #[must_use = "await the future"]
    async fn count_active_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError>;

    /// Return `true` when at least one other active member holds an owner role
    /// or matches the organization's attributed primary owner principal.
    #[must_use = "await the future"]
    async fn has_other_active_owner(
        &self,
        organization_id: &Uuid,
        excluded_user_id: &Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError>;
}

/// Write operations for `OrganizationMember` entities
#[async_trait]
pub trait OrganizationMemberWriteRepository: Send + Sync {
    /// Check if user is a member of organization
    #[must_use = "await the future"]
    async fn is_member(&self, organization_id: &Uuid, user_id: &Uuid) -> Result<bool, DomainError>;

    /// Save member (create or update)
    #[must_use = "await the future"]
    async fn save(&self, member: &OrganizationMember) -> Result<OrganizationMember, DomainError>;

    /// Delete member by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;

    /// Delete members by organization ID
    #[must_use = "await the future"]
    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `OrganizationMember` repository
#[async_trait]
pub trait OrganizationMemberRepository:
    Send + Sync + OrganizationMemberReadRepository + OrganizationMemberWriteRepository
{
}

/// Repository port for Permission entities (read-only)
#[async_trait]
pub trait PermissionReadRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Permission>, DomainError>;
    #[must_use = "await the future"]
    async fn find_by_level(
        &self,
        level: &PermissionLevel,
    ) -> Result<Option<Permission>, DomainError>;
    #[must_use = "await the future"]
    async fn find_all(&self) -> Result<Vec<Permission>, DomainError>;
}

/// Combined Permission repository (alias for read-only)
#[async_trait]
pub trait PermissionRepository: Send + Sync + PermissionReadRepository {}

/// Repository port for Resource entities (read-only)
#[async_trait]
pub trait ResourceReadRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Resource>, DomainError>;
    #[must_use = "await the future"]
    async fn find_by_type(&self, resource_type: &str) -> Result<Option<Resource>, DomainError>;
    #[must_use = "await the future"]
    async fn find_all(&self) -> Result<Vec<Resource>, DomainError>;
}

/// Combined Resource repository (alias for read-only)
#[async_trait]
pub trait ResourceRepository: Send + Sync + ResourceReadRepository {}

/// Read operations for `RolePermission` entities
#[async_trait]
pub trait RolePermissionReadRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<RolePermission>, DomainError>;
    #[must_use = "await the future"]
    async fn find_by_organization_role(
        &self,
        organization_id: &Uuid,
        resource_type: &str,
        permission: &str,
    ) -> Result<Option<RolePermission>, DomainError>;
    #[must_use = "await the future"]
    async fn find_by_organization_roles(
        &self,
        organization_id: &Uuid,
        role_permissions: &[RolePermission],
    ) -> Result<Vec<RolePermission>, DomainError>;
    #[must_use = "await the future"]
    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<RolePermission>, DomainError>;
}

/// Write operations for `RolePermission` entities
#[async_trait]
pub trait RolePermissionWriteRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn save(
        &self,
        organization_id: &Uuid,
        role_permission: &RolePermission,
    ) -> Result<RolePermission, DomainError>;
    #[must_use = "await the future"]
    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `RolePermission` repository
#[async_trait]
pub trait RolePermissionRepository:
    Send + Sync + RolePermissionReadRepository + RolePermissionWriteRepository
{
}

/// Read operations for `MemberRole` entities
#[async_trait]
pub trait MemberRoleReadRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn find_by_organization_member(
        &self,
        member_id: &Uuid,
    ) -> Result<Vec<OrganizationMemberRolePermission>, DomainError>;
}

/// Write operations for `MemberRole` entities
#[async_trait]
pub trait MemberRoleWriteRepository: Send + Sync {
    #[must_use = "await the future"]
    async fn save(
        &self,
        member_role: &OrganizationMemberRolePermission,
    ) -> Result<OrganizationMemberRolePermission, DomainError>;
    #[must_use = "await the future"]
    async fn delete_by_organization_member(&self, member_id: &Uuid) -> Result<(), DomainError>;
    #[must_use = "await the future"]
    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `MemberRole` repository
#[async_trait]
pub trait MemberRoleRepository:
    Send + Sync + MemberRoleReadRepository + MemberRoleWriteRepository
{
}

/// Read operations for `OrganizationInvitation` entities
#[async_trait]
pub trait OrganizationInvitationReadRepository: Send + Sync {
    /// Find invitation by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationInvitation>, DomainError>;

    /// Find invitation by token
    #[must_use = "await the future"]
    async fn find_by_token(
        &self,
        token: &str,
    ) -> Result<Option<OrganizationInvitation>, DomainError>;

    /// Find invitations by organization
    #[must_use = "await the future"]
    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<OrganizationInvitation>, DomainError>;

    /// Find invitations by aggregate id
    #[must_use = "await the future"]
    async fn find_by_aggregate_id(
        &self,
        aggregate_id: &str,
    ) -> Result<Vec<OrganizationInvitation>, DomainError>;

    /// Find pending invitations by organization and aggregate id
    #[must_use = "await the future"]
    async fn find_by_organization_and_aggregate_id_status(
        &self,
        organization_id: &Uuid,
        aggregate_id: &str,
        status: &InvitationStatus,
    ) -> Result<Option<OrganizationInvitation>, DomainError>;

    /// Find invitations by status
    #[must_use = "await the future"]
    async fn find_by_status(
        &self,
        status: &InvitationStatus,
    ) -> Result<Vec<OrganizationInvitation>, DomainError>;

    /// Find expired invitations
    #[must_use = "await the future"]
    async fn find_expired(&self) -> Result<Vec<OrganizationInvitation>, DomainError>;

    /// Count invitations by organization
    #[must_use = "await the future"]
    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError>;

    /// Count pending invitations by organization
    #[must_use = "await the future"]
    async fn count_pending_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError>;
}

/// Write operations for `OrganizationInvitation` entities
#[async_trait]
pub trait OrganizationInvitationWriteRepository: Send + Sync {
    /// Save invitation (create or update)
    #[must_use = "await the future"]
    async fn save(
        &self,
        invitation: &OrganizationInvitation,
    ) -> Result<OrganizationInvitation, DomainError>;

    /// Delete invitation by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;

    /// Atomically transition an invitation from `Pending` to `Cancelled`.
    #[must_use = "await the future"]
    async fn cancel_pending(&self, organization_id: &Uuid, id: &Uuid) -> Result<bool, DomainError>;
}

/// Combined `OrganizationInvitation` repository
#[async_trait]
pub trait OrganizationInvitationRepository:
    Send + Sync + OrganizationInvitationReadRepository + OrganizationInvitationWriteRepository
{
}

/// Read operations for `ExternalProvider` entities
#[async_trait]
pub trait ExternalProviderReadRepository: Send + Sync {
    /// Find provider by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ExternalProvider>, DomainError>;

    /// Find provider by source
    #[must_use = "await the future"]
    async fn find_by_source(
        &self,
        provider_source: &str,
    ) -> Result<Option<ExternalProvider>, DomainError>;

    /// Find all providers
    #[must_use = "await the future"]
    async fn find_all(&self) -> Result<Vec<ExternalProvider>, DomainError>;

    /// Find active providers
    #[must_use = "await the future"]
    async fn find_active(&self) -> Result<Vec<ExternalProvider>, DomainError>;
}

/// Write operations for `ExternalProvider` entities
#[async_trait]
pub trait ExternalProviderWriteRepository: Send + Sync {
    /// Save provider (create or update)
    #[must_use = "await the future"]
    async fn save(&self, provider: &ExternalProvider) -> Result<ExternalProvider, DomainError>;

    /// Delete provider by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `ExternalProvider` repository
#[async_trait]
pub trait ExternalProviderRepository:
    Send + Sync + ExternalProviderReadRepository + ExternalProviderWriteRepository
{
}

/// Read operations for `ExternalLink` entities
#[async_trait]
pub trait ExternalLinkReadRepository: Send + Sync {
    /// Find link by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ExternalLink>, DomainError>;

    /// Find links by organization
    #[must_use = "await the future"]
    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<ExternalLink>, DomainError>;

    /// Find link by organization and provider
    #[must_use = "await the future"]
    async fn find_by_organization_and_provider(
        &self,
        organization_id: &Uuid,
        provider_id: &Uuid,
    ) -> Result<Option<ExternalLink>, DomainError>;

    /// Find links with sync enabled
    #[must_use = "await the future"]
    async fn find_sync_enabled(&self) -> Result<Vec<ExternalLink>, DomainError>;

    /// Find links that need sync (enabled and not recently synced)
    #[must_use = "await the future"]
    async fn find_needing_sync(&self, max_age_hours: i64)
        -> Result<Vec<ExternalLink>, DomainError>;

    /// Count links by organization
    #[must_use = "await the future"]
    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError>;
}

/// Write operations for `ExternalLink` entities
#[async_trait]
pub trait ExternalLinkWriteRepository: Send + Sync {
    /// Save link (create or update)
    #[must_use = "await the future"]
    async fn save(&self, link: &ExternalLink) -> Result<ExternalLink, DomainError>;

    /// Delete link by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `ExternalLink` repository
#[async_trait]
pub trait ExternalLinkRepository:
    Send + Sync + ExternalLinkReadRepository + ExternalLinkWriteRepository
{
}

/// Read operations for `SyncJob` entities
#[async_trait]
pub trait SyncJobReadRepository: Send + Sync {
    /// Find job by ID
    #[must_use = "await the future"]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<SyncJob>, DomainError>;

    /// Find jobs by external link
    #[must_use = "await the future"]
    async fn find_by_external_link(&self, link_id: &Uuid) -> Result<Vec<SyncJob>, DomainError>;

    /// Find jobs by organization
    #[must_use = "await the future"]
    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<SyncJob>, DomainError>;

    /// Find jobs by status
    #[must_use = "await the future"]
    async fn find_by_status(&self, status: &SyncJobStatus) -> Result<Vec<SyncJob>, DomainError>;

    /// Find running jobs
    #[must_use = "await the future"]
    async fn find_running(&self) -> Result<Vec<SyncJob>, DomainError>;

    /// Find running jobs for external link
    #[must_use = "await the future"]
    async fn find_running_by_external_link(
        &self,
        link_id: &Uuid,
    ) -> Result<Vec<SyncJob>, DomainError>;

    /// Find recent jobs (last N days)
    #[must_use = "await the future"]
    async fn find_recent(&self, days: i64) -> Result<Vec<SyncJob>, DomainError>;

    /// Count jobs by external link
    #[must_use = "await the future"]
    async fn count_by_external_link(&self, link_id: &Uuid) -> Result<i64, DomainError>;

    /// Count running jobs
    #[must_use = "await the future"]
    async fn count_running(&self) -> Result<i64, DomainError>;
}

/// Write operations for `SyncJob` entities
#[async_trait]
pub trait SyncJobWriteRepository: Send + Sync {
    /// Save job (create or update)
    #[must_use = "await the future"]
    async fn save(&self, job: &SyncJob) -> Result<SyncJob, DomainError>;

    /// Delete job by ID
    #[must_use = "await the future"]
    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError>;
}

/// Combined `SyncJob` repository
#[async_trait]
pub trait SyncJobRepository: Send + Sync + SyncJobReadRepository + SyncJobWriteRepository {}
