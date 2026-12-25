//! Shared role-hierarchy and owner-protection invariants for Hive membership
//! and invitation mutations.

use hive_domain::{
    entity::{MemberStatus, PermissionLevel, RolePermission},
    service::MemberService,
    Organization, OrganizationMember,
};
use rustycog::core::error::DomainError;
use uuid::Uuid;

use crate::ApplicationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RoleTier {
    Standard,
    Admin,
    Owner,
}

#[must_use]
pub(crate) fn roles_tier(roles: &[RolePermission]) -> RoleTier {
    let mut tier = RoleTier::Standard;
    for role in roles {
        match role.permission.level {
            PermissionLevel::Owner => return RoleTier::Owner,
            PermissionLevel::Admin => tier = RoleTier::Admin,
            PermissionLevel::Write | PermissionLevel::Read => {}
        }
    }
    tier
}

#[must_use]
pub(crate) fn is_primary_owner(organization: &Organization, user_id: Uuid, issuer: &str) -> bool {
    organization.owner_user_id == user_id && organization.owner_issuer.as_deref() == Some(issuer)
}

#[must_use]
pub(crate) fn member_tier(organization: &Organization, member: &OrganizationMember) -> RoleTier {
    if is_primary_owner(organization, member.user_id, &member.issuer) {
        return RoleTier::Owner;
    }
    let mut tier = RoleTier::Standard;
    for grant in &member.roles {
        match grant.role_permission.permission.level {
            PermissionLevel::Owner => return RoleTier::Owner,
            PermissionLevel::Admin => tier = RoleTier::Admin,
            PermissionLevel::Write | PermissionLevel::Read => {}
        }
    }
    tier
}

async fn resolve_actor_tier(
    member_service: &dyn MemberService,
    organization: &Organization,
    actor_id: Uuid,
    actor_issuer: &str,
) -> Result<RoleTier, ApplicationError> {
    if actor_issuer.trim().is_empty() {
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Authenticated actor authority is required for privileged role operations",
        )));
    }
    let actor = member_service
        .get_member(organization.id, actor_id, actor_issuer)
        .await
        .map_err(|error| match error {
            DomainError::EntityNotFound { .. } => ApplicationError::Domain(
                DomainError::permission_denied("Caller is not an organization member"),
            ),
            other => ApplicationError::Domain(other),
        })?;
    if actor.status != MemberStatus::Active {
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Inactive organization member cannot perform privileged role operations",
        )));
    }
    Ok(member_tier(organization, &actor))
}

pub(crate) async fn require_can_assign_roles(
    member_service: &dyn MemberService,
    organization: &Organization,
    actor_id: Uuid,
    actor_issuer: &str,
    roles: &[RolePermission],
) -> Result<(), ApplicationError> {
    let requested = roles_tier(roles);
    let actor_tier =
        resolve_actor_tier(member_service, organization, actor_id, actor_issuer).await?;
    match requested {
        RoleTier::Owner if actor_tier != RoleTier::Owner => Err(ApplicationError::Domain(
            DomainError::permission_denied("Only organization owners can assign owner roles"),
        )),
        RoleTier::Admin | RoleTier::Standard if actor_tier < RoleTier::Admin => {
            Err(ApplicationError::Domain(DomainError::permission_denied(
                "Only organization admins or owners can manage organization members or invitations",
            )))
        }
        _ => Ok(()),
    }
}

async fn has_other_owner(
    member_service: &dyn MemberService,
    organization: &Organization,
    excluded_user_id: Uuid,
    excluded_issuer: &str,
) -> Result<bool, ApplicationError> {
    if let Some(primary_issuer) = organization.owner_issuer.as_deref() {
        if !(organization.owner_user_id == excluded_user_id && primary_issuer == excluded_issuer) {
            if let Ok(primary) = member_service
                .get_member(organization.id, organization.owner_user_id, primary_issuer)
                .await
            {
                if primary.status == MemberStatus::Active {
                    return Ok(true);
                }
            }
        }
    }
    member_service
        .has_other_active_owner(organization.id, excluded_user_id, excluded_issuer)
        .await
        .map_err(ApplicationError::Domain)
}

pub(crate) async fn require_can_modify_or_remove_target(
    member_service: &dyn MemberService,
    organization: &Organization,
    actor_id: Uuid,
    actor_issuer: &str,
    target: &OrganizationMember,
    new_roles: Option<&[RolePermission]>,
) -> Result<(), ApplicationError> {
    let keeps_owner = new_roles.is_some_and(|roles| roles_tier(roles) == RoleTier::Owner);
    if !keeps_owner
        && organization.owner_user_id == target.user_id
        && organization.owner_issuer.is_none()
    {
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Unattributed legacy organization owner cannot be removed or demoted",
        )));
    }
    let target_tier = member_tier(organization, target);
    let losing_owner = target_tier == RoleTier::Owner && !keeps_owner;
    if losing_owner {
        if is_primary_owner(organization, target.user_id, &target.issuer) {
            return Err(ApplicationError::Domain(DomainError::permission_denied(
                "Primary organization owner cannot be removed or demoted",
            )));
        }
        if !has_other_owner(member_service, organization, target.user_id, &target.issuer).await? {
            return Err(ApplicationError::Domain(DomainError::permission_denied(
                "Cannot remove or demote the last organization owner",
            )));
        }
    }

    let required_actor_tier = new_roles
        .map_or(target_tier, |roles| target_tier.max(roles_tier(roles)))
        .max(RoleTier::Admin);
    let actor_tier =
        resolve_actor_tier(member_service, organization, actor_id, actor_issuer).await?;
    if actor_tier < required_actor_tier {
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Insufficient organization role authority for target member",
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use hive_domain::{
        entity::{
            OrganizationMemberRolePermission, Permission, PermissionLevel, Resource, RolePermission,
        },
        service::MemberService,
        Organization, OrganizationMember,
    };
    use rustycog::core::error::DomainError;
    use uuid::Uuid;

    use super::{require_can_assign_roles, require_can_modify_or_remove_target};

    const ISSUER: &str = "https://platform.example/iam";

    struct StubMembers(Vec<OrganizationMember>);

    #[async_trait::async_trait]
    impl MemberService for StubMembers {
        async fn add_member(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: Vec<RolePermission>,
            _: Option<Uuid>,
        ) -> Result<OrganizationMember, DomainError> {
            unreachable!()
        }
        async fn remove_member(&self, _: Uuid, _: Uuid, _: &str) -> Result<(), DomainError> {
            unreachable!()
        }
        async fn remove_organization_members(&self, _: Uuid) -> Result<(), DomainError> {
            unreachable!()
        }
        async fn get_member(
            &self,
            org_id: Uuid,
            user_id: Uuid,
            issuer: &str,
        ) -> Result<OrganizationMember, DomainError> {
            self.0
                .iter()
                .find(|m| m.organization_id == org_id && m.user_id == user_id && m.issuer == issuer)
                .cloned()
                .ok_or_else(|| DomainError::entity_not_found("member", "stub"))
        }
        async fn list_members(
            &self,
            org_id: Uuid,
            page: u32,
            page_size: u32,
        ) -> Result<Vec<OrganizationMember>, DomainError> {
            let start = usize::try_from(page.saturating_mul(page_size)).unwrap_or(usize::MAX);
            let len = usize::try_from(page_size).unwrap_or(usize::MAX);
            Ok(self
                .0
                .iter()
                .filter(|m| m.organization_id == org_id)
                .skip(start)
                .take(len)
                .cloned()
                .collect())
        }
        async fn count_members(&self, _: Uuid) -> Result<i64, DomainError> {
            Ok(i64::try_from(self.0.len()).unwrap_or(0))
        }
        async fn list_active_members(
            &self,
            org_id: Uuid,
        ) -> Result<Vec<OrganizationMember>, DomainError> {
            self.list_members(org_id, 0, 100).await
        }
    }

    fn role(org_id: Uuid, level: PermissionLevel) -> RolePermission {
        RolePermission::new(
            None,
            Some(level.to_str().to_string()),
            org_id,
            &Permission::new(level, None, None),
            &Resource::new("organization".into(), None, None),
            None,
        )
    }

    fn member_with(org_id: Uuid, user_id: Uuid, level: PermissionLevel) -> OrganizationMember {
        let member_id = Uuid::new_v4();
        let rp = role(org_id, level);
        let mut member = OrganizationMember::new(org_id, user_id, ISSUER, None);
        member.id = Some(member_id);
        member.update_roles(vec![OrganizationMemberRolePermission::new(
            None,
            &org_id,
            &member_id,
            &rp,
            Utc::now(),
        )]);
        member
    }

    #[tokio::test]
    async fn role_hierarchy_blocks_privilege_escalation_and_owner_demotion() {
        let owner_id = Uuid::new_v4();
        let second_owner_id = Uuid::new_v4();
        let admin_id = Uuid::new_v4();
        let writer_id = Uuid::new_v4();
        let mut org = Organization::new("Acme".into(), "acme".into(), None, owner_id).unwrap();
        org.owner_issuer = Some(ISSUER.into());

        let primary_owner = member_with(org.id, owner_id, PermissionLevel::Owner);
        let second_owner = member_with(org.id, second_owner_id, PermissionLevel::Owner);
        let admin = member_with(org.id, admin_id, PermissionLevel::Admin);
        let writer = member_with(org.id, writer_id, PermissionLevel::Write);
        let svc = StubMembers(vec![
            primary_owner.clone(),
            second_owner.clone(),
            admin.clone(),
            writer.clone(),
        ]);

        let admin_roles = [role(org.id, PermissionLevel::Admin)];
        let owner_roles = [role(org.id, PermissionLevel::Owner)];
        let read_roles = [role(org.id, PermissionLevel::Read)];

        assert!(
            require_can_assign_roles(&svc, &org, writer_id, ISSUER, &admin_roles)
                .await
                .is_err()
        );
        assert!(
            require_can_assign_roles(&svc, &org, admin_id, ISSUER, &owner_roles)
                .await
                .is_err()
        );
        assert!(
            require_can_assign_roles(&svc, &org, owner_id, ISSUER, &owner_roles)
                .await
                .is_ok()
        );
        assert!(require_can_modify_or_remove_target(
            &svc,
            &org,
            writer_id,
            ISSUER,
            &admin,
            Some(&read_roles)
        )
        .await
        .is_err());
        assert!(require_can_modify_or_remove_target(
            &svc,
            &org,
            admin_id,
            ISSUER,
            &second_owner,
            None
        )
        .await
        .is_err());
        assert!(require_can_modify_or_remove_target(
            &svc,
            &org,
            owner_id,
            ISSUER,
            &primary_owner,
            Some(&read_roles)
        )
        .await
        .is_err());
        assert!(require_can_modify_or_remove_target(
            &svc,
            &org,
            owner_id,
            ISSUER,
            &second_owner,
            None
        )
        .await
        .is_ok());
    }

    #[tokio::test]
    async fn upward_promotion_inactive_actors_legacy_owner_and_last_owner_pagination_are_enforced()
    {
        let creator_id = Uuid::new_v4();
        let sole_owner_id = Uuid::new_v4();
        let admin_id = Uuid::new_v4();
        let writer_id = Uuid::new_v4();
        let mut org = Organization::new("Acme".into(), "acme".into(), None, creator_id).unwrap();
        org.owner_issuer = None;

        let legacy_creator = member_with(org.id, creator_id, PermissionLevel::Write);
        let sole_owner = member_with(org.id, sole_owner_id, PermissionLevel::Owner);
        let mut suspended_admin = member_with(org.id, admin_id, PermissionLevel::Admin);
        suspended_admin.suspend().unwrap();
        let writer = member_with(org.id, writer_id, PermissionLevel::Write);

        let admin_roles = [role(org.id, PermissionLevel::Admin)];
        let owner_roles = [role(org.id, PermissionLevel::Owner)];
        let read_roles = [role(org.id, PermissionLevel::Read)];

        let sole_svc = StubMembers(vec![
            legacy_creator.clone(),
            sole_owner.clone(),
            suspended_admin,
            writer.clone(),
        ]);
        assert_writer_and_owner_guards(&sole_svc, &org, writer_id, sole_owner_id, &writer).await;
        assert!(
            require_can_assign_roles(&sole_svc, &org, admin_id, ISSUER, &admin_roles)
                .await
                .is_err()
        );
        assert!(require_can_modify_or_remove_target(
            &sole_svc,
            &org,
            sole_owner_id,
            ISSUER,
            &legacy_creator,
            Some(&read_roles),
        )
        .await
        .is_err());
        assert!(require_can_modify_or_remove_target(
            &sole_svc,
            &org,
            sole_owner_id,
            ISSUER,
            &sole_owner,
            Some(&read_roles),
        )
        .await
        .is_err());

        let mut paged = vec![sole_owner.clone()];
        for _ in 0..105 {
            paged.push(member_with(org.id, Uuid::new_v4(), PermissionLevel::Read));
        }
        let page1_owner = member_with(org.id, Uuid::new_v4(), PermissionLevel::Owner);
        paged.push(page1_owner);
        let paged_svc = StubMembers(paged);
        for next_roles in [&owner_roles[..], &read_roles[..]] {
            assert!(require_can_modify_or_remove_target(
                &paged_svc,
                &org,
                sole_owner_id,
                ISSUER,
                &sole_owner,
                Some(next_roles),
            )
            .await
            .is_ok());
        }
    }

    async fn assert_writer_and_owner_guards(
        svc: &StubMembers,
        org: &Organization,
        writer_id: Uuid,
        _sole_owner_id: Uuid,
        writer: &OrganizationMember,
    ) {
        let admin_roles = [role(org.id, PermissionLevel::Admin)];
        let read_roles = [role(org.id, PermissionLevel::Read)];
        for next_roles in [&admin_roles[..], &read_roles[..]] {
            assert!(require_can_modify_or_remove_target(
                svc,
                org,
                writer_id,
                ISSUER,
                writer,
                Some(next_roles),
            )
            .await
            .is_err());
        }
        assert!(
            require_can_assign_roles(svc, org, writer_id, ISSUER, &read_roles)
                .await
                .is_err()
        );
    }
}
