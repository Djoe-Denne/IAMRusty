mod creation;
mod invitation;

use async_trait::async_trait;
use chrono::Utc;
use delivery_envelope::SealingKey;
use hive_application::{
    organization_admission::{Operation, Refusal, SharedBudget},
    ApplicationError, HiveOutboxUnitOfWork,
};
use hive_domain::{
    port::repository::directory_enrollment::PENDING_DELETION_RULE, Organization,
    OrganizationInvitation, OrganizationMember, OrganizationMemberRolePermission, RolePermission,
};
use rustycog::core::error::DomainError;
use rustycog::db::DbConnectionPool;
use rustycog::events::DomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QuerySelect, Statement,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use uuid::Uuid;

use crate::authorization::Change;
use crate::repository::{
    ExternalLinkWriteRepositoryImpl, MemberRoleWriteRepositoryImpl,
    OrganizationMemberReadRepositoryImpl, OrganizationMemberWriteRepositoryImpl,
    OrganizationWriteRepositoryImpl, PermissionReadRepositoryImpl, ResourceReadRepositoryImpl,
    RolePermissionReadRepositoryImpl, RolePermissionWriteRepositoryImpl,
    SyncJobWriteRepositoryImpl,
};

/// Database-verified organization authority scoped to an existing row in
/// `organizations` after establishing transaction-local `app.current_org_id`.
struct RegisteredHiveOrg(Uuid);

impl tenant_vault::TenantAuthority for RegisteredHiveOrg {
    fn current_owner(&self) -> Option<Uuid> {
        (!self.0.is_nil()).then_some(self.0)
    }
}

/// Newly-minted organization authority used only while inserting a brand-new
/// organization row (before it exists in `organizations`). Existing-organization
/// mutations must continue using [`RegisteredHiveOrg`] and [`begin_scoped_org_txn`].
struct NewHiveOrganization(Uuid);

impl tenant_vault::TenantAuthority for NewHiveOrganization {
    fn current_owner(&self) -> Option<Uuid> {
        (!self.0.is_nil()).then_some(self.0)
    }
}

#[derive(Clone)]
pub struct HiveOutboxUnitOfWorkImpl {
    db: DbConnectionPool,
    outbox: OutboxRecorder,
    delivery: Option<SealingKey>,
    organization_budget: Option<SharedBudget>,
    wake: Option<authorization_journal::wake::WakePublisher>,
}

async fn begin_scoped_org_txn(
    conn: &sea_orm::DatabaseConnection,
    organization_id: Uuid,
) -> Result<tenant_vault::ScopedTenantTxn<RegisteredHiveOrg>, ApplicationError> {
    if organization_id.is_nil() {
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Invalid organization scope",
        )));
    }
    let authority = RegisteredHiveOrg(organization_id);
    let cap =
        tenant_vault::VerifiedTenantCap::verify(&authority, organization_id).map_err(|_| {
            ApplicationError::Domain(DomainError::permission_denied("Invalid organization scope"))
        })?;
    let scoped = cap.begin(conn).await.map_err(|_| {
        ApplicationError::internal_error("failed to initialize scoped Hive transaction")
    })?;
    let row = match scoped
        .transaction()
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM organizations WHERE id = $1",
            [organization_id.into()],
        ))
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => {
            let _ = scoped.rollback().await;
            return Err(ApplicationError::Domain(DomainError::entity_not_found(
                "Organization",
                &organization_id.to_string(),
            )));
        }
        Err(_) => {
            let _ = scoped.rollback().await;
            return Err(ApplicationError::internal_error(
                "failed to resolve Hive organization authority",
            ));
        }
    };
    let found: Option<Uuid> = row.try_get("", "id").ok();
    if found != Some(organization_id) {
        let _ = scoped.rollback().await;
        return Err(ApplicationError::Domain(DomainError::permission_denied(
            "Invalid organization scope",
        )));
    }
    Ok(scoped)
}

async fn begin_scoped_new_org_txn(
    conn: &sea_orm::DatabaseConnection,
    organization_id: Uuid,
) -> Result<tenant_vault::ScopedTenantTxn<NewHiveOrganization>, ApplicationError> {
    let authority = NewHiveOrganization(organization_id);
    let cap =
        tenant_vault::VerifiedTenantCap::verify(&authority, organization_id).map_err(|_| {
            ApplicationError::Domain(DomainError::permission_denied("Invalid organization scope"))
        })?;
    cap.begin(conn).await.map_err(|_| {
        ApplicationError::internal_error("failed to initialize scoped Hive transaction")
    })
}

impl HiveOutboxUnitOfWorkImpl {
    pub const fn new(db: DbConnectionPool, outbox: OutboxRecorder) -> Self {
        Self {
            db,
            outbox,
            delivery: None,
            organization_budget: None,
            wake: None,
        }
    }

    #[must_use]
    pub const fn with_delivery(mut self, key: Option<SealingKey>) -> Self {
        self.delivery = key;
        self
    }

    #[must_use]
    pub fn with_organization_budget(mut self, budget: SharedBudget) -> Self {
        self.organization_budget = Some(budget);
        self
    }

    #[must_use]
    pub fn with_wake(mut self, wake: Option<authorization_journal::wake::WakePublisher>) -> Self {
        self.wake = wake;
        self
    }

    async fn begin_for_org(
        &self,
        organization_id: Uuid,
    ) -> Result<tenant_vault::ScopedTenantTxn<RegisteredHiveOrg>, ApplicationError> {
        let conn = self.db.get_write_connection();
        begin_scoped_org_txn(conn.as_ref(), organization_id).await
    }

    async fn begin_for_new_org(
        &self,
        organization_id: Uuid,
    ) -> Result<tenant_vault::ScopedTenantTxn<NewHiveOrganization>, ApplicationError> {
        let conn = self.db.get_write_connection();
        begin_scoped_new_org_txn(conn.as_ref(), organization_id).await
    }

    async fn begin(&self) -> Result<DatabaseTransaction, ApplicationError> {
        self.db.begin_write_transaction().await.map_err(|e| {
            ApplicationError::internal_error(&format!("failed to begin write transaction: {e}"))
        })
    }

    async fn lock_organization_shared(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
    ) -> Result<Organization, ApplicationError> {
        use crate::repository::{
            entity::organizations, organization_repository::OrganizationMapper,
        };

        let row = organizations::Entity::find_by_id(organization_id)
            .lock_shared()
            .one(txn)
            .await
            .map_err(|e| ApplicationError::Domain(DomainError::internal_error(&e.to_string())))?
            .ok_or_else(|| {
                ApplicationError::Domain(DomainError::entity_not_found(
                    "Organization",
                    &organization_id.to_string(),
                ))
            })?;
        Ok(OrganizationMapper::to_domain(row))
    }

    async fn lock_organization_exclusive(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
    ) -> Result<Organization, ApplicationError> {
        use crate::repository::{
            entity::organizations, organization_repository::OrganizationMapper,
        };

        let row = organizations::Entity::find_by_id(organization_id)
            .lock_exclusive()
            .one(txn)
            .await
            .map_err(|e| ApplicationError::Domain(DomainError::internal_error(&e.to_string())))?
            .ok_or_else(|| {
                ApplicationError::Domain(DomainError::entity_not_found(
                    "Organization",
                    &organization_id.to_string(),
                ))
            })?;
        Ok(OrganizationMapper::to_domain(row))
    }

    async fn accept_invitation_in_txn(
        &self,
        txn: &DatabaseTransaction,
        preflight: &invitation::Snapshot,
        actor: &rustycog::permission::PrincipalRef,
        deadline: Instant,
    ) -> Result<OrganizationMember, ApplicationError> {
        let expected = &preflight.invitation;
        let organization = Self::lock_organization_shared(txn, expected.organization_id).await?;
        let mut invitation = preflight.recheck_locked(txn, deadline).await?;
        let user_id = actor.subject;
        let issuer = actor.issuer.as_str();
        let accepted_at = invitation::consume(txn, &mut invitation).await?;
        let member = Self::persist_new_member_for_verified_org(
            txn,
            invitation.organization_id,
            user_id,
            issuer,
            invitation.role_permissions,
            Some(invitation.invited_by_user_id),
        )
        .await?;
        let roles: Vec<hive_domain::Role> = member
            .roles
            .iter()
            .map(|grant| {
                hive_domain::Role::new(
                    grant.role_permission.permission.level.to_str().to_string(),
                    grant.role_permission.resource.name.clone(),
                )
            })
            .collect();
        let mut joined = hive_domain::MemberJoinedEvent::new(
            invitation.organization_id,
            organization.name.clone(),
            user_id,
            roles,
            member.joined_at.unwrap_or(accepted_at),
        );
        joined.issuer = Some(issuer.to_string());
        Change::joined(&member)
            .record(
                txn,
                &self.outbox,
                &hive_domain::HiveDomainEvent::MemberJoined(joined),
            )
            .await?;
        let mut accepted = hive_domain::InvitationAcceptedEvent::new(
            invitation.organization_id,
            organization.name,
            invitation.id,
            user_id,
            accepted_at,
        );
        accepted.issuer = Some(actor.issuer.clone());
        self.record(
            txn,
            &hive_domain::HiveDomainEvent::InvitationAccepted(accepted),
        )
        .await?;
        // Waiting for membership, role or outbox locks must not extend preflight.
        invitation::validate_freshness(expected, deadline)?;
        Ok(member)
    }

    async fn record(
        &self,
        txn: &DatabaseTransaction,
        event: &dyn DomainEvent,
    ) -> Result<(), ApplicationError> {
        self.outbox.record(txn, event).await.map_err(|e| {
            ApplicationError::internal_error(&format!("failed to record Hive outbox event: {e}"))
        })
    }

    async fn finish_and_wake<T>(
        &self,
        txn: DatabaseTransaction,
        result: Result<T, ApplicationError>,
    ) -> Result<T, ApplicationError> {
        let out = Self::finish(txn, result).await?;
        if let Some(wake) = &self.wake {
            wake.signal_and_await_local(std::time::Duration::from_millis(50))
                .await;
        }
        Ok(out)
    }

    async fn finish_scoped_and_wake<A, T>(
        &self,
        scoped: tenant_vault::ScopedTenantTxn<A>,
        result: Result<T, ApplicationError>,
    ) -> Result<T, ApplicationError> {
        let out = match result {
            Ok(value) => {
                scoped.commit().await.map_err(|_| {
                    ApplicationError::internal_error("failed to commit scoped Hive transaction")
                })?;
                value
            }
            Err(error) => {
                if let Err(rollback_error) = scoped.rollback().await {
                    tracing::error!(
                        ?rollback_error,
                        "failed to rollback scoped Hive transaction"
                    );
                }
                return Err(error);
            }
        };
        if let Some(wake) = &self.wake {
            wake.signal_and_await_local(std::time::Duration::from_millis(50))
                .await;
        }
        Ok(out)
    }

    async fn finish_scoped<A, T>(
        scoped: tenant_vault::ScopedTenantTxn<A>,
        result: Result<T, ApplicationError>,
    ) -> Result<T, ApplicationError> {
        match result {
            Ok(value) => {
                scoped.commit().await.map_err(|_| {
                    ApplicationError::internal_error("failed to commit scoped Hive transaction")
                })?;
                Ok(value)
            }
            Err(error) => {
                if let Err(rollback_error) = scoped.rollback().await {
                    tracing::error!(
                        ?rollback_error,
                        "failed to rollback scoped Hive transaction"
                    );
                }
                Err(error)
            }
        }
    }

    async fn finish<T>(
        txn: DatabaseTransaction,
        result: Result<T, ApplicationError>,
    ) -> Result<T, ApplicationError> {
        match result {
            Ok(value) => {
                txn.commit().await.map_err(|e| {
                    ApplicationError::internal_error(&format!(
                        "failed to commit write transaction: {e}"
                    ))
                })?;
                Ok(value)
            }
            Err(error) => {
                if let Err(rollback_error) = txn.rollback().await {
                    tracing::error!(
                        "failed to rollback Hive write transaction: {}",
                        rollback_error
                    );
                }
                Err(error)
            }
        }
    }

    async fn persist_new_organization(
        txn: &DatabaseTransaction,
        organization: &Organization,
        issuer: &str,
    ) -> Result<Organization, ApplicationError> {
        if OrganizationWriteRepositoryImpl::exists_by_slug_with_connection(txn, &organization.slug)
            .await?
        {
            return Err(ApplicationError::Domain(
                DomainError::resource_already_exists(
                    "Organization",
                    &format!("slug={}", organization.slug),
                ),
            ));
        }

        let saved_org =
            OrganizationWriteRepositoryImpl::insert_new_local(txn, organization).await?;

        let permissions = PermissionReadRepositoryImpl::find_all_with_connection(txn).await?;
        let resources = ResourceReadRepositoryImpl::find_all_with_connection(txn).await?;
        let mut roles = Vec::new();
        for permission in &permissions {
            for resource in &resources {
                let name = format!("{}:{}", resource.name, permission.level.to_str());
                let role = RolePermission::new(
                    None,
                    Some(name),
                    saved_org.id,
                    permission,
                    resource,
                    Some(Utc::now()),
                );
                roles.push(
                    RolePermissionWriteRepositoryImpl::save_with_connection(
                        txn,
                        &saved_org.id,
                        &role,
                    )
                    .await?,
                );
            }
        }

        let owner_role = roles
            .iter()
            .find(|role| {
                role.resource.name == "organization" && role.permission.level.to_str() == "owner"
            })
            .cloned()
            .ok_or_else(|| {
                ApplicationError::Domain(DomainError::entity_not_found(
                    "RolePermission",
                    "resource_type=organization, permission=owner",
                ))
            })?;

        let member =
            OrganizationMember::new(saved_org.id, organization.owner_user_id, issuer, None);
        let saved_member =
            OrganizationMemberWriteRepositoryImpl::save_with_connection(txn, &member).await?;
        let member_id = saved_member.id.ok_or_else(|| {
            ApplicationError::internal_error("saved owner member is missing an id")
        })?;
        let member_role = OrganizationMemberRolePermission::new(
            None,
            &saved_org.id,
            &member_id,
            &owner_role,
            Utc::now(),
        );
        MemberRoleWriteRepositoryImpl::save_with_connection(txn, &member_role).await?;

        Ok(saved_org)
    }

    async fn persist_new_member(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
    ) -> Result<OrganizationMember, ApplicationError> {
        Self::lock_organization_shared(txn, organization_id).await?;
        Self::persist_new_member_for_verified_org(
            txn,
            organization_id,
            user_id,
            issuer,
            roles,
            added_by_user_id,
        )
        .await
    }

    async fn persist_new_member_for_verified_org(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
    ) -> Result<OrganizationMember, ApplicationError> {
        let mut already_member = false;
        for candidate in hive_domain::membership_lookup_issuers(issuer) {
            if OrganizationMemberReadRepositoryImpl::find_by_organization_issuer_and_user_with_connection(
                txn,
                &organization_id,
                &candidate,
                &user_id,
            )
            .await?
            .is_some()
            {
                already_member = true;
                break;
            }
        }
        if already_member {
            return Err(ApplicationError::Domain(
                DomainError::resource_already_exists(
                    "OrganizationMember",
                    &format!(
                        "user_id={user_id}, organization_id={organization_id}, issuer={issuer}"
                    ),
                ),
            ));
        }

        let resolved_roles = Self::resolve_replacement_roles(txn, organization_id, &roles).await?;
        let member = OrganizationMember::new(organization_id, user_id, issuer, added_by_user_id);
        let mut saved_member =
            OrganizationMemberWriteRepositoryImpl::save_with_connection(txn, &member).await?;
        let member_id = saved_member.id.ok_or_else(|| {
            ApplicationError::Domain(DomainError::invalid_input("Member ID is required"))
        })?;

        let mut assigned_roles = Vec::with_capacity(resolved_roles.len());
        for role in resolved_roles {
            let new_role = OrganizationMemberRolePermission::new(
                None,
                &organization_id,
                &member_id,
                &role,
                Utc::now(),
            );
            assigned_roles.push(
                MemberRoleWriteRepositoryImpl::save_with_connection(txn, &new_role)
                    .await
                    .map_err(|_| {
                        ApplicationError::Domain(DomainError::BusinessRuleViolation {
                            rule: "Trying to add roles to a unexisting member".to_string(),
                        })
                    })?,
            );
        }
        saved_member.update_roles(assigned_roles);
        let grants = saved_member.roles.clone();
        let mut saved_member =
            OrganizationMemberWriteRepositoryImpl::save_with_connection(txn, &saved_member).await?;
        saved_member.roles = grants;
        Ok(saved_member)
    }

    async fn lock_member_for_replacement(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<OrganizationMember, ApplicationError> {
        use crate::repository::{
            entity::organization_members, organization_member_repository::OrganizationMemberMapper,
        };

        rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID"))
        })?;
        // Lock the parent even when it has no grants. The locked query also
        // revalidates the exact identity; a concurrently deleted member is absent.
        let members = organization_members::Entity::find()
            .filter(organization_members::Column::OrganizationId.eq(organization_id))
            .filter(organization_members::Column::Issuer.eq(issuer))
            .filter(organization_members::Column::UserId.eq(user_id))
            .limit(2)
            .lock_exclusive()
            .all(txn)
            .await
            .map_err(|e| ApplicationError::internal_error(&e.to_string()))?;
        if members.len() > 1 {
            return Err(ApplicationError::Domain(
                DomainError::BusinessRuleViolation {
                    rule: "MEMBER_PRINCIPAL_AMBIGUOUS".into(),
                },
            ));
        }
        let member = members.first().ok_or_else(|| {
            ApplicationError::Domain(DomainError::entity_not_found(
                "OrganizationMember",
                &format!("user_id={user_id}, organization_id={organization_id}, issuer={issuer}"),
            ))
        })?;
        let mut domain =
            OrganizationMemberMapper::to_domain(member).map_err(ApplicationError::Domain)?;
        OrganizationMemberReadRepositoryImpl::hydrate_member_roles_with_connection(
            txn,
            &mut domain,
        )
        .await
        .map_err(ApplicationError::Domain)?;
        Ok(domain)
    }

    fn tier_of_roles(roles: &[RolePermission]) -> u8 {
        let mut tier = 0_u8;
        for role in roles {
            match role.permission.level {
                hive_domain::entity::PermissionLevel::Owner => return 2,
                hive_domain::entity::PermissionLevel::Admin => tier = 1,
                hive_domain::entity::PermissionLevel::Write
                | hive_domain::entity::PermissionLevel::Read => {}
            }
        }
        tier
    }

    fn tier_of_member(organization: &Organization, member: &OrganizationMember) -> u8 {
        if organization.owner_user_id == member.user_id
            && organization.owner_issuer.as_deref() == Some(member.issuer.as_str())
        {
            return 2;
        }
        let mut tier = 0_u8;
        for grant in &member.roles {
            match grant.role_permission.permission.level {
                hive_domain::entity::PermissionLevel::Owner => return 2,
                hive_domain::entity::PermissionLevel::Admin => tier = 1,
                hive_domain::entity::PermissionLevel::Write
                | hive_domain::entity::PermissionLevel::Read => {}
            }
        }
        tier
    }

    async fn enforce_transactional_member_rbac(
        txn: &DatabaseTransaction,
        organization: &Organization,
        target: &OrganizationMember,
        new_roles: Option<&[RolePermission]>,
        actor: Option<(Uuid, &str)>,
    ) -> Result<(), ApplicationError> {
        let keeps_owner = new_roles.is_some_and(|roles| Self::tier_of_roles(roles) == 2);
        if !keeps_owner
            && organization.owner_user_id == target.user_id
            && organization.owner_issuer.is_none()
        {
            return Err(ApplicationError::Domain(DomainError::permission_denied(
                "Unattributed legacy organization owner cannot be removed or demoted",
            )));
        }
        let target_tier = Self::tier_of_member(organization, target);
        if target_tier == 2 && !keeps_owner {
            if organization.owner_user_id == target.user_id
                && organization.owner_issuer.as_deref() == Some(target.issuer.as_str())
            {
                return Err(ApplicationError::Domain(DomainError::permission_denied(
                    "Primary organization owner cannot be removed or demoted",
                )));
            }
            let has_other =
                OrganizationMemberReadRepositoryImpl::has_other_active_owner_with_connection(
                    txn,
                    organization.id,
                    target.user_id,
                    &target.issuer,
                )
                .await
                .map_err(ApplicationError::Domain)?;
            if !has_other {
                return Err(ApplicationError::Domain(DomainError::permission_denied(
                    "Cannot remove or demote the last organization owner",
                )));
            }
        }
        if let Some((actor_id, actor_issuer)) = actor {
            let required = new_roles
                .map_or(target_tier, |roles| {
                    target_tier.max(Self::tier_of_roles(roles))
                })
                .max(1);
            let actor_member = OrganizationMemberReadRepositoryImpl::find_by_organization_issuer_and_user_with_connection(
                txn,
                &organization.id,
                actor_issuer,
                &actor_id,
            )
            .await
            .map_err(ApplicationError::Domain)?
            .ok_or_else(|| {
                ApplicationError::Domain(DomainError::permission_denied(
                    "Caller is not an organization member",
                ))
            })?;
            if actor_member.status != hive_domain::entity::MemberStatus::Active
                || Self::tier_of_member(organization, &actor_member) < required
            {
                return Err(ApplicationError::Domain(DomainError::permission_denied(
                    "Insufficient organization role authority for target member",
                )));
            }
        }
        Ok(())
    }

    async fn resolve_replacement_roles(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
        roles: &[RolePermission],
    ) -> Result<Vec<RolePermission>, ApplicationError> {
        let mut requested = BTreeSet::new();
        for role in roles {
            if role.organization_id != organization_id {
                return Err(ApplicationError::Domain(DomainError::invalid_input(
                    "ROLE_ORGANIZATION_MISMATCH",
                )));
            }
            requested.insert((
                role.organization_id,
                role.resource.name.clone(),
                role.permission.level.to_str().to_string(),
            ));
        }
        if requested.is_empty() {
            return Ok(Vec::new());
        }
        let candidates =
            RolePermissionReadRepositoryImpl::find_by_organization_roles_with_connection(
                txn,
                &organization_id,
                roles,
            )
            .await?;
        let mut resolved = BTreeMap::new();
        for role in candidates {
            let key = (
                role.organization_id,
                role.resource.name.clone(),
                role.permission.level.to_str().to_string(),
            );
            // The repository's independent IN predicates can return a product
            // of resources and permissions. Only requested exact pairs qualify.
            if requested.contains(&key)
                && (role.id.is_none() || resolved.insert(key, role).is_some())
            {
                return Err(ApplicationError::internal_error(
                    "Replacement role is missing its ID or is ambiguous",
                ));
            }
        }
        if resolved.len() != requested.len() {
            return Err(ApplicationError::Domain(DomainError::entity_not_found(
                "RolePermission",
                "requested member grants",
            )));
        }
        Ok(resolved.into_values().collect())
    }

    async fn replace_member_roles_with_optional_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        roles: Vec<RolePermission>,
        actor: Option<(Uuid, &str)>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError> {
        let scoped = self.begin_for_org(organization_id).await?;
        let txn = scoped.transaction();
        let result = async {
            let organization = Self::lock_organization_exclusive(txn, organization_id).await?;
            let mut member =
                Self::lock_member_for_replacement(txn, organization_id, user_id, issuer).await?;
            let resolved_roles =
                Self::resolve_replacement_roles(txn, organization_id, &roles).await?;
            Self::enforce_transactional_member_rbac(
                txn,
                &organization,
                &member,
                Some(&resolved_roles),
                actor,
            )
            .await?;
            let member_id = member.id.ok_or_else(|| {
                ApplicationError::internal_error("locked member is missing an ID")
            })?;
            let change = Change::member(txn, &member).await?;
            MemberRoleWriteRepositoryImpl::delete_by_organization_member_with_connection(
                txn, &member_id,
            )
            .await?;
            let mut grants = Vec::with_capacity(resolved_roles.len());
            for role in resolved_roles {
                let grant = OrganizationMemberRolePermission::new(
                    None,
                    &organization_id,
                    &member_id,
                    &role,
                    Utc::now(),
                );
                grants
                    .push(MemberRoleWriteRepositoryImpl::save_with_connection(txn, &grant).await?);
            }
            member.update_roles(grants);
            let mut saved =
                OrganizationMemberWriteRepositoryImpl::save_with_connection(txn, &member).await?;
            // Persistence maps membership metadata, not its loaded grants.
            saved.roles = member.roles;
            change.record(txn, &self.outbox, event.as_ref()).await?;
            Ok(saved)
        }
        .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn remove_member_with_optional_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: &str,
        actor: Option<(Uuid, &str)>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        let scoped = self.begin_for_org(organization_id).await?;
        let txn = scoped.transaction();
        let result = async {
            let organization = Self::lock_organization_exclusive(txn, organization_id).await?;
            let member =
                Self::lock_member_for_replacement(txn, organization_id, user_id, issuer).await?;
            Self::enforce_transactional_member_rbac(txn, &organization, &member, None, actor)
                .await?;
            let member_id = member.id.ok_or_else(|| {
                ApplicationError::Domain(DomainError::invalid_input("Member ID is required"))
            })?;
            let change = Change::member(txn, &member).await?;
            OrganizationMemberWriteRepositoryImpl::delete_by_id_with_connection(txn, &member_id)
                .await?;
            change.record(txn, &self.outbox, event.as_ref()).await?;
            Ok(())
        }
        .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn delete_organization_inner(
        &self,
        organization_id: Uuid,
        actor: Option<(Uuid, &str)>,
        mut event: hive_domain::OrganizationDeletedEvent,
    ) -> Result<(), ApplicationError> {
        let scoped = self.begin_for_org(organization_id).await?;
        let txn = scoped.transaction();
        let result = async {
            use crate::repository::entity::{organization_members, organizations};
            let organization = organizations::Entity::find_by_id(organization_id)
                .lock_exclusive()
                .one(txn)
                .await
                .map_err(|_| {
                    ApplicationError::internal_error("failed to lock organization writer")
                })?
                .ok_or_else(|| {
                    ApplicationError::Domain(DomainError::entity_not_found(
                        "Organization",
                        &organization_id.to_string(),
                    ))
                })?;
            let owner_issuer = organization.owner_issuer.clone().ok_or_else(|| {
                ApplicationError::Domain(DomainError::invalid_input("EVENT_PRINCIPAL_UNRESOLVED"))
            })?;
            rustycog::permission::PrincipalRef::new(&owner_issuer, organization.owner_user_id)
                .map_err(|_| {
                    ApplicationError::Domain(DomainError::invalid_input(
                        "EVENT_PRINCIPAL_UNRESOLVED",
                    ))
                })?;
            Self::ensure_delete_actor_is_owner(txn, &organization, actor).await?;
            Self::ensure_no_pending_directory_enrollment(txn, organization_id).await?;
            let members = organization_members::Entity::find()
                .filter(organization_members::Column::OrganizationId.eq(organization_id))
                .lock_exclusive()
                .all(txn)
                .await
                .map_err(|_| {
                    ApplicationError::internal_error(
                        "failed to snapshot organization member principals",
                    )
                })?;
            let mut principals = Vec::with_capacity(members.len());
            for member in members {
                rustycog::permission::PrincipalRef::new(&member.issuer, member.user_id).map_err(
                    |_| {
                        ApplicationError::Domain(DomainError::invalid_input(
                            "EVENT_PRINCIPAL_UNRESOLVED",
                        ))
                    },
                )?;
                principals.push(hive_domain::MemberPrincipal {
                    issuer: member.issuer,
                    user_id: member.user_id,
                });
            }
            event.organization_id = organization_id;
            event.owner_user_id = organization.owner_user_id;
            event.owner_issuer = Some(owner_issuer);
            event.member_user_ids = principals.iter().map(|member| member.user_id).collect();
            event.member_principals = Some(principals);
            let change = Change::deletion(txn, organization_id).await?;
            MemberRoleWriteRepositoryImpl::delete_by_organization_with_connection(
                txn,
                &organization_id,
            )
            .await?;
            OrganizationMemberWriteRepositoryImpl::delete_by_organization_with_connection(
                txn,
                &organization_id,
            )
            .await?;
            OrganizationWriteRepositoryImpl::delete_by_id_with_connection(txn, &organization_id)
                .await?;
            let deleted = hive_domain::HiveDomainEvent::OrganizationDeleted(event);
            change.record(txn, &self.outbox, &deleted).await?;
            Ok(())
        }
        .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn ensure_delete_actor_is_owner(
        txn: &DatabaseTransaction,
        organization: &crate::repository::entity::organizations::Model,
        actor: Option<(Uuid, &str)>,
    ) -> Result<(), ApplicationError> {
        let Some((actor_id, actor_issuer)) = actor else {
            return Ok(());
        };
        if organization.owner_user_id == actor_id
            && organization.owner_issuer.as_deref() == Some(actor_issuer)
        {
            return Ok(());
        }
        let member = OrganizationMemberReadRepositoryImpl::find_by_organization_issuer_and_user_with_connection(
            txn,
            &organization.id,
            actor_issuer,
            &actor_id,
        )
        .await
        .map_err(ApplicationError::Domain)?
        .ok_or_else(|| {
            ApplicationError::Domain(DomainError::permission_denied(
                "Only organization owners can delete an organization",
            ))
        })?;
        let domain_org = crate::repository::organization_repository::OrganizationMapper::to_domain(
            organization.clone(),
        );
        if member.status != hive_domain::entity::MemberStatus::Active
            || Self::tier_of_member(&domain_org, &member) < 2
        {
            return Err(ApplicationError::Domain(DomainError::permission_denied(
                "Only organization owners can delete an organization",
            )));
        }
        Ok(())
    }

    async fn ensure_no_pending_directory_enrollment(
        txn: &DatabaseTransaction,
        organization_id: Uuid,
    ) -> Result<(), ApplicationError> {
        if txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM hive_directory_enrollments
             WHERE organization_id=$1 AND phase IN ('reserved','iam_fenced')",
                [organization_id.into()],
            ))
            .await
            .map_err(|_| ApplicationError::internal_error("failed to read directory enrollment"))?
            .is_some()
        {
            return Err(ApplicationError::Domain(
                DomainError::business_rule_violation(PENDING_DELETION_RULE),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl HiveOutboxUnitOfWork for HiveOutboxUnitOfWorkImpl {
    async fn create_organization(
        &self,
        mut organization: Organization,
        issuer: String,
        protection: hive_domain::port::custody::Selection,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<Organization, ApplicationError> {
        rustycog::permission::PrincipalRef::new(&issuer, organization.owner_user_id).map_err(
            |_| ApplicationError::Domain(DomainError::invalid_input("PRINCIPAL_INVALID")),
        )?;
        if organization
            .owner_issuer
            .as_deref()
            .is_some_and(|owner| owner != issuer)
        {
            return Err(ApplicationError::Domain(DomainError::invalid_input(
                "PRINCIPAL_INVALID",
            )));
        }
        organization.owner_issuer = Some(issuer.clone());
        if protection.intent.is_nil()
            || organization.description.is_some()
            || organization.avatar_url.is_some()
        {
            return Err(ApplicationError::Domain(DomainError::invalid_input(
                "CREATION_SCOPE",
            )));
        }
        organization.settings =
            serde_json::json!({"visibility":"Private","protection":protection.mode});
        let scoped = self.begin_for_new_org(organization.id).await?;
        let txn = scoped.transaction();
        let result = async {
            if let Some(previous) =
                creation::reserve(txn, &organization, &issuer, protection).await?
            {
                return Ok(previous);
            }
            let saved = Self::persist_new_organization(txn, &organization, &issuer).await?;
            creation::initialize(txn, &saved, &issuer, protection).await?;
            Change::created(saved.id)
                .record(txn, &self.outbox, event.as_ref())
                .await?;
            Ok(saved)
        }
        .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn update_organization(
        &self,
        organization: Organization,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<Organization, ApplicationError> {
        let scoped = self.begin_for_org(organization.id).await?;
        let txn = scoped.transaction();
        let result = async {
            let current = Self::lock_organization_exclusive(txn, organization.id).await?;
            if (current.owner_user_id, &current.owner_issuer)
                != (organization.owner_user_id, &organization.owner_issuer)
            {
                return Err(ApplicationError::Domain(DomainError::invalid_input(
                    "Organization metadata cannot change owner authority",
                )));
            }
            let saved =
                OrganizationWriteRepositoryImpl::save_with_connection(txn, &organization).await?;
            self.record(txn, event.as_ref()).await?;
            Ok(saved)
        }
        .await;
        Self::finish_scoped(scoped, result).await
    }

    async fn delete_organization(
        &self,
        organization_id: Uuid,
        event: hive_domain::OrganizationDeletedEvent,
    ) -> Result<(), ApplicationError> {
        self.delete_organization_inner(organization_id, None, event)
            .await
    }

    async fn delete_organization_as_actor(
        &self,
        organization_id: Uuid,
        actor: (Uuid, &str),
        event: hive_domain::OrganizationDeletedEvent,
    ) -> Result<(), ApplicationError> {
        self.delete_organization_inner(organization_id, Some(actor), event)
            .await
    }

    async fn add_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        added_by_user_id: Option<Uuid>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError> {
        let scoped = self.begin_for_org(organization_id).await?;
        let txn = scoped.transaction();
        let result = async {
            let saved = Self::persist_new_member(
                txn,
                organization_id,
                user_id,
                &issuer,
                roles,
                added_by_user_id,
            )
            .await?;
            Change::joined(&saved)
                .record(txn, &self.outbox, event.as_ref())
                .await?;
            Ok(saved)
        }
        .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn replace_member_roles(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError> {
        self.replace_member_roles_with_optional_actor(
            organization_id,
            user_id,
            &issuer,
            roles,
            None,
            event,
        )
        .await
    }

    async fn replace_member_roles_as_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        roles: Vec<RolePermission>,
        actor: (Uuid, &str),
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<OrganizationMember, ApplicationError> {
        self.replace_member_roles_with_optional_actor(
            organization_id,
            user_id,
            &issuer,
            roles,
            Some(actor),
            event,
        )
        .await
    }

    async fn remove_member(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        self.remove_member_with_optional_actor(organization_id, user_id, &issuer, None, event)
            .await
    }

    async fn remove_member_as_actor(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
        issuer: String,
        actor: (Uuid, &str),
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        self.remove_member_with_optional_actor(
            organization_id,
            user_id,
            &issuer,
            Some(actor),
            event,
        )
        .await
    }

    async fn accept_invitation(
        &self,
        token: &str,
        user_id: Uuid,
        issuer: &str,
        directory: &dyn hive_domain::port::directory::DirectoryAdmission,
        addresses: &dyn hive_domain::port::invitation::VerifiedAddress,
    ) -> Result<OrganizationMember, ApplicationError> {
        let actor = rustycog::permission::PrincipalRef::new(issuer, user_id).map_err(|_| {
            ApplicationError::Domain(DomainError::permission_denied(
                "Organization access unavailable",
            ))
        })?;
        let digest = OrganizationInvitation::digest(token);
        let preflight =
            invitation::Snapshot::read(self.db.get_write_connection().as_ref(), &digest, false)
                .await?;
        // External checks and Redis budget finish before beginning the write transaction.
        let deadline =
            invitation::admit(&preflight.invitation, &actor, directory, addresses).await?;
        self.organization_budget
            .as_ref()
            .ok_or(Refusal::Unavailable)?
            .charge(preflight.invitation.organization_id, Operation::Write)
            .await?;
        let scoped = self
            .begin_for_org(preflight.invitation.organization_id)
            .await?;
        let result = self
            .accept_invitation_in_txn(scoped.transaction(), &preflight, &actor, deadline)
            .await;
        self.finish_scoped_and_wake(scoped, result).await
    }

    async fn save_external_link(
        &self,
        link: hive_domain::ExternalLink,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<hive_domain::ExternalLink, ApplicationError> {
        let scoped = self.begin_for_org(link.organization_id).await?;
        let txn = scoped.transaction();
        let result = async {
            let saved = ExternalLinkWriteRepositoryImpl::save_with_connection(txn, &link).await?;
            self.record(txn, event.as_ref()).await?;
            Ok(saved)
        }
        .await;
        Self::finish_scoped(scoped, result).await
    }

    async fn save_sync_job(
        &self,
        job: hive_domain::SyncJob,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<hive_domain::SyncJob, ApplicationError> {
        let txn = self.begin().await?;
        let result = async {
            let saved = SyncJobWriteRepositoryImpl::save_with_connection(&txn, &job).await?;
            self.record(&txn, event.as_ref()).await?;
            Ok(saved)
        }
        .await;
        Self::finish(txn, result).await
    }

    async fn record_event(
        &self,
        event: Box<dyn DomainEvent + 'static>,
    ) -> Result<(), ApplicationError> {
        let txn = self.begin().await?;
        let result = self.record(&txn, event.as_ref()).await;
        Self::finish(txn, result).await
    }
}

#[cfg(test)]
mod rls_scope_tests {
    use super::{begin_scoped_new_org_txn, begin_scoped_org_txn, HiveOutboxUnitOfWorkImpl};
    use hive_application::ApplicationError;
    use sea_orm::{DbBackend, MockDatabase};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn row_uuid(col: &str, id: Uuid) -> BTreeMap<String, sea_orm::Value> {
        BTreeMap::from([(col.to_owned(), sea_orm::Value::from(id))])
    }

    fn row_str(col: &str, value: &str) -> BTreeMap<String, sea_orm::Value> {
        BTreeMap::from([(col.to_owned(), sea_orm::Value::from(value.to_owned()))])
    }

    #[tokio::test]
    async fn begin_scoped_org_txn_verifies_db_existence_and_finishes_commit_or_rollback() {
        let org = Uuid::new_v4();
        let other = Uuid::new_v4();

        let empty_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row_str("tenant_scope", &org.to_string())],
                Vec::<BTreeMap<String, sea_orm::Value>>::new(),
            ])
            .into_connection();
        assert!(begin_scoped_org_txn(&empty_db, Uuid::nil()).await.is_err());
        assert!(begin_scoped_org_txn(&empty_db, org).await.is_err());

        let mismatch_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row_str("tenant_scope", &org.to_string())],
                vec![row_uuid("id", other)],
            ])
            .into_connection();
        assert!(begin_scoped_org_txn(&mismatch_db, org).await.is_err());

        let commit_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row_str("tenant_scope", &org.to_string())],
                vec![row_uuid("id", org)],
            ])
            .into_connection();
        let scoped = begin_scoped_org_txn(&commit_db, org).await.unwrap();
        assert_eq!(scoped.organization(), org);
        assert_eq!(
            HiveOutboxUnitOfWorkImpl::finish_scoped(scoped, Ok(42))
                .await
                .unwrap(),
            42
        );

        let rb_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row_str("tenant_scope", &org.to_string())],
                vec![row_uuid("id", org)],
            ])
            .into_connection();
        let scoped_rb = begin_scoped_org_txn(&rb_db, org).await.unwrap();
        assert!(HiveOutboxUnitOfWorkImpl::finish_scoped(
            scoped_rb,
            Err::<(), _>(ApplicationError::internal_error("boom")),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn begin_scoped_new_org_txn_rejects_nil_and_scopes_creation() {
        let org = Uuid::new_v4();
        let nil_db = MockDatabase::new(DbBackend::Postgres).into_connection();
        assert!(begin_scoped_new_org_txn(&nil_db, Uuid::nil())
            .await
            .is_err());

        let commit_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row_str("tenant_scope", &org.to_string())]])
            .into_connection();
        let scoped = begin_scoped_new_org_txn(&commit_db, org).await.unwrap();
        assert_eq!(scoped.organization(), org);
        assert_eq!(
            HiveOutboxUnitOfWorkImpl::finish_scoped(scoped, Ok(7))
                .await
                .unwrap(),
            7
        );
    }
}
