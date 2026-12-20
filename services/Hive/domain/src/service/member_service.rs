use uuid::Uuid;

use crate::{
    entity::{MemberStatus, OrganizationMember, RolePermission},
    port::{OrganizationMemberRepository, OrganizationRepository},
    service::role_service::RoleService,
};
use rustycog::core::error::DomainError;
use std::sync::Arc;
use tracing::debug;

/// Domain service for organization member management
pub struct MemberServiceImpl<MR, OR, RS>
where
    MR: OrganizationMemberRepository,
    OR: OrganizationRepository,
    RS: RoleService,
{
    member_repo: Arc<MR>,
    organization_repo: Arc<OR>,
    role_service: Arc<RS>,
}

#[async_trait::async_trait]
pub trait MemberService: Send + Sync {
    /**
     * Add a member to an organization
     *
     * @param `organization_id` - The ID of the organization to add the member to
     * @param `user_id` - The ID of the user to add as a member
     * @param roles - The roles to assign to the member
     * @param `added_by_user_id` - The ID of the user who added the member. If Option empty, bypass permission check, used for system operations such as owner creation
     */
    async fn add_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
    ) -> Result<OrganizationMember, DomainError>;

    /**
     * Remove a member from an organization
     *
     * @param `organization_id` - The ID of the organization to remove the member from
     * @param `user_id` - The ID of the user to remove as a member
     * @param `issuer` - Trust-domain issuer of the member principal
     * @param `removed_by_user_id` - The ID of the user who removed the member. If Option empty, bypass permission check, used for system operations such as owner removal
     */
    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), DomainError>;

    /**
     * Remove all members from an organization
     *
     * @param `organization_id` - The ID of the organization to remove the members from
     */
    async fn remove_organization_members(&self, organization_id: Uuid) -> Result<(), DomainError>;

    /**
     * Get a member by organization, issuer, and user ID
     *
     * @param `organization_id` - The ID of the organization to get the member from
     * @param `user_id` - The ID of the user to get as a member
     * @param `issuer` - Trust-domain issuer of the member principal
     */
    async fn get_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationMember, DomainError>;

    /**
     * List all members of an organization
     *
     * @param `organization_id` - The ID of the organization to list the members of
     */
    async fn list_members(
        &self,
        organization_id: Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError>;

    /// Count all memberships in the organization, regardless of status or issuer.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the repository count fails.
    async fn count_members(&self, organization_id: Uuid) -> Result<i64, DomainError>;

    /**
     * List active members of an organization
     *
     * @param `organization_id` - The ID of the organization to list the active members of
     */
    async fn list_active_members(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrganizationMember>, DomainError>;

    /// Return `true` when another active member holds `PermissionLevel::Owner`.
    async fn has_other_active_owner(
        &self,
        organization_id: Uuid,
        excluded_user_id: Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError> {
        let mut page = 0_u32;
        let page_size = 100_u32;
        loop {
            let batch = self.list_members(organization_id, page, page_size).await?;
            let fetched = batch.len();
            if batch.iter().any(|candidate| {
                candidate.status == MemberStatus::Active
                    && !(candidate.user_id == excluded_user_id
                        && candidate.issuer == excluded_issuer)
                    && candidate.roles.iter().any(|grant| {
                        grant.role_permission.permission.level
                            == crate::entity::PermissionLevel::Owner
                    })
            }) {
                return Ok(true);
            }
            if u32::try_from(fetched).unwrap_or(u32::MAX) < page_size {
                return Ok(false);
            }
            page = page.saturating_add(1);
        }
    }
}

impl<MR, OR, RS> MemberServiceImpl<MR, OR, RS>
where
    MR: OrganizationMemberRepository,
    OR: OrganizationRepository,
    RS: RoleService,
{
    /// Create a new member service
    pub const fn new(
        member_repo: Arc<MR>,
        organization_repo: Arc<OR>,
        role_service: Arc<RS>,
    ) -> Self {
        Self {
            member_repo,
            organization_repo,
            role_service,
        }
    }

    async fn find_member_for_principal(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        for candidate in crate::entity::membership_lookup_issuers(issuer) {
            if let Some(member) = self
                .member_repo
                .find_by_organization_issuer_and_user(&organization_id, &candidate, &user_id)
                .await?
            {
                return Ok(Some(member));
            }
        }
        Ok(None)
    }

    /// Assign the initial roles when adding a new member, not a replacement path.
    async fn assign_initial_member_roles(
        &self,
        member: &mut OrganizationMember,
        roles: Vec<RolePermission>,
    ) -> Result<OrganizationMember, DomainError> {
        let member_id = member
            .id
            .ok_or_else(|| DomainError::internal_error("member missing id after persist"))?;

        let new_roles = self
            .role_service
            .add_roles(&member.organization_id, &member_id, roles)
            .await?;
        member.update_roles(new_roles);
        self.member_repo.save(member).await
    }
}

#[async_trait::async_trait]
impl<MR, OR, RS> MemberService for MemberServiceImpl<MR, OR, RS>
where
    MR: OrganizationMemberRepository,
    OR: OrganizationRepository,
    RS: RoleService,
{
    /// Add a member to an organization
    async fn add_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
    ) -> Result<OrganizationMember, DomainError> {
        debug!(
            "Adding user {} as member to organization: {:?}",
            user_id, organization_id
        );
        // Validate organization exists
        let _ = self
            .organization_repo
            .find_by_id(&organization_id)
            .await?
            .ok_or_else(|| {
                DomainError::entity_not_found("Organization", &organization_id.to_string())
            })?;

        // Already a member under the JWT issuer or the historical platform alias.
        if self
            .find_member_for_principal(organization_id, user_id, issuer)
            .await?
            .is_some()
        {
            return Err(DomainError::resource_already_exists(
                "OrganizationMember",
                &format!("user_id={user_id}, organization_id={organization_id}, issuer={issuer}"),
            ));
        }

        // Create new member
        let member = OrganizationMember::new(organization_id, user_id, issuer, added_by_user_id);
        let mut saved_member = self.member_repo.save(&member).await?;

        let roles = self
            .role_service
            .find_role_permissions_by_organization(&organization_id, &roles)
            .await?;

        // Add roles to member
        let updated_member = self
            .assign_initial_member_roles(&mut saved_member, roles)
            .await?;

        Ok(updated_member)
    }

    /// Remove a member from an organization
    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), DomainError> {
        // Validate organization exists
        self.organization_repo
            .find_by_id(&organization_id)
            .await?
            .ok_or_else(|| {
                DomainError::entity_not_found("Organization", &organization_id.to_string())
            })?;

        let member = self
            .find_member_for_principal(organization_id, user_id, issuer)
            .await?
            .ok_or_else(|| {
                DomainError::entity_not_found(
                    "OrganizationMember",
                    &format!(
                        "user_id={user_id}, organization_id={organization_id}, issuer={issuer}"
                    ),
                )
            })?;

        // Remove the member
        let member_id = member
            .id
            .ok_or_else(|| DomainError::internal_error("member missing id after persist"))?;
        self.member_repo.delete_by_id(&member_id).await?;

        Ok(())
    }

    /// Remove all members from an organization
    async fn remove_organization_members(&self, organization_id: Uuid) -> Result<(), DomainError> {
        self.member_repo
            .delete_by_organization(&organization_id)
            .await?;
        Ok(())
    }

    /// Get a member by organization, issuer, and user ID
    async fn get_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationMember, DomainError> {
        self.find_member_for_principal(organization_id, user_id, issuer)
            .await?
            .ok_or_else(|| {
                DomainError::entity_not_found(
                    "OrganizationMember",
                    &format!(
                        "user_id={user_id}, organization_id={organization_id}, issuer={issuer}"
                    ),
                )
            })
    }

    /// List all members of an organization
    async fn list_members(
        &self,
        organization_id: Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        self.member_repo
            .find_by_organization(&organization_id, page, page_size)
            .await
    }

    /// List active members of an organization
    async fn list_active_members(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        // Validate organization exists
        self.organization_repo
            .find_by_id(&organization_id)
            .await?
            .ok_or_else(|| {
                DomainError::entity_not_found("Organization", &organization_id.to_string())
            })?;

        self.member_repo
            .find_by_organization_and_status(&organization_id, &MemberStatus::Active)
            .await
    }

    async fn has_other_active_owner(
        &self,
        organization_id: Uuid,
        excluded_user_id: Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError> {
        self.member_repo
            .has_other_active_owner(&organization_id, &excluded_user_id, excluded_issuer)
            .await
    }

    async fn count_members(&self, organization_id: Uuid) -> Result<i64, DomainError> {
        self.member_repo
            .count_by_organization(&organization_id)
            .await
    }
}
