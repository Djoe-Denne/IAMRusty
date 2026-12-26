//! `OrganizationMemberRepository` `SeaORM` implementation

use async_trait::async_trait;
use hive_domain::entity::{MemberStatus, OrganizationMember};
use hive_domain::port::repository::{
    OrganizationMemberReadRepository, OrganizationMemberRepository,
    OrganizationMemberWriteRepository,
};
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    Order, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{
    organization_member_role_permissions, organization_members,
    prelude::{
        OrganizationMemberRolePermissions, OrganizationMembers,
        RolePermissions as OrganizationRolePermissions,
    },
};

pub struct OrganizationMemberMapper;

impl OrganizationMemberMapper {
    /// Maps a persisted organization-member row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `model.status` is not a recognized [`MemberStatus`].
    pub fn to_domain(
        model: &organization_members::Model,
    ) -> Result<OrganizationMember, DomainError> {
        let status = match model.status.to_lowercase().as_str() {
            "pending" => MemberStatus::Pending,
            "active" => MemberStatus::Active,
            "suspended" => MemberStatus::Suspended,
            _ => {
                return Err(DomainError::invalid_input(&format!(
                    "Invalid member status: {}",
                    model.status
                )))
            }
        };

        Ok(OrganizationMember {
            id: Some(model.id),
            organization_id: model.organization_id,
            user_id: model.user_id,
            issuer: model.issuer.clone(),
            roles: vec![],
            status,
            invited_by_user_id: model.invited_by_user_id,
            invited_at: model.invited_at,
            joined_at: model.joined_at,
            created_at: model.created_at,
            updated_at: model.updated_at,
        })
    }

    #[must_use]
    pub fn to_active_model(member: &OrganizationMember) -> organization_members::ActiveModel {
        let status_str = match member.status {
            MemberStatus::Pending => "pending",
            MemberStatus::Active => "active",
            MemberStatus::Suspended => "suspended",
        };

        organization_members::ActiveModel {
            id: ActiveValue::Set(member.id.unwrap_or_else(Uuid::new_v4)),
            organization_id: ActiveValue::Set(member.organization_id),
            user_id: ActiveValue::Set(member.user_id),
            issuer: ActiveValue::Set(member.issuer.clone()),
            status: ActiveValue::Set(status_str.to_string()),
            invited_by_user_id: ActiveValue::Set(member.invited_by_user_id),
            invited_at: ActiveValue::Set(member.invited_at),
            joined_at: ActiveValue::Set(member.joined_at),
            created_at: ActiveValue::Set(member.created_at),
            updated_at: ActiveValue::Set(member.updated_at),
        }
    }
}

/// Read repository implementation
#[derive(Clone)]
pub struct OrganizationMemberReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationMemberReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Hydrates `member.roles` from `organization_member_role_permissions` without mutating `updated_at`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the grant query or permission mapping fails.
    pub async fn hydrate_member_roles_with_connection<C>(
        db: &C,
        member: &mut OrganizationMember,
    ) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        let Some(member_id) = member.id else {
            return Ok(());
        };
        let rows = OrganizationMemberRolePermissions::find()
            .filter(organization_member_role_permissions::Column::MemberId.eq(member_id))
            .find_also_related(OrganizationRolePermissions)
            .all(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let mut roles = Vec::with_capacity(rows.len());
        for (member_role, role_permission) in rows {
            let role_permission = role_permission.ok_or_else(|| {
                DomainError::internal_error("member role missing related role_permission")
            })?;
            roles.push(super::member_role_repository::MemberRoleMapper::to_domain(
                &member_role,
                role_permission,
            )?);
        }
        member.roles = roles;
        Ok(())
    }

    /// Constant-size existential query checking whether another active member
    /// holds an `owner` grant or matches the attributed primary owner principal.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the SQL query fails.
    pub async fn has_other_active_owner_with_connection<C>(
        db: &C,
        organization_id: Uuid,
        excluded_user_id: Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError>
    where
        C: ConnectionTrait,
    {
        use sea_orm::Statement;

        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                r"
SELECT 1
FROM organization_members m
JOIN organizations o ON o.id = m.organization_id
LEFT JOIN organization_member_role_permissions g ON g.member_id = m.id
LEFT JOIN role_permissions p
    ON p.id = g.role_permission_id AND p.organization_id = m.organization_id
WHERE m.organization_id = $1
  AND LOWER(m.status) = 'active'
  AND NOT (m.user_id = $2 AND m.issuer = $3)
  AND (
      LOWER(p.permission_id) = 'owner'
      OR (o.owner_issuer IS NOT NULL AND m.user_id = o.owner_user_id AND m.issuer = o.owner_issuer)
  )
LIMIT 1
                ",
                [
                    organization_id.into(),
                    excluded_user_id.into(),
                    excluded_issuer.into(),
                ],
            ))
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        Ok(row.is_some())
    }

    /// Loads the membership for `(organization_id, issuer, user_id)`, if any.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query fails or `status` is not a recognized [`MemberStatus`].
    pub async fn find_by_organization_issuer_and_user_with_connection<C>(
        db: &C,
        organization_id: &Uuid,
        issuer: &str,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError>
    where
        C: ConnectionTrait,
    {
        let models = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .filter(organization_members::Column::Issuer.eq(issuer))
            .filter(organization_members::Column::UserId.eq(*user_id))
            .limit(2)
            .all(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if models.len() > 1 {
            return Err(DomainError::BusinessRuleViolation {
                rule: "MEMBER_PRINCIPAL_AMBIGUOUS".into(),
            });
        }
        let model = models.first();

        match model {
            Some(model) => {
                let mut member = OrganizationMemberMapper::to_domain(model)?;
                Self::hydrate_member_roles_with_connection(db, &mut member).await?;
                Ok(Some(member))
            }
            None => Ok(None),
        }
    }

    /// Loads the membership for `organization_id` and `user_id`, if any.
    ///
    /// Prefer [`Self::find_by_organization_issuer_and_user_with_connection`] when issuer is known.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query fails or `status` is not a recognized [`MemberStatus`].
    pub async fn find_by_organization_and_user_with_connection<C>(
        db: &C,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError>
    where
        C: ConnectionTrait,
    {
        let members = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .filter(organization_members::Column::UserId.eq(*user_id))
            .limit(2)
            .all(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if members.len() > 1 {
            return Err(DomainError::BusinessRuleViolation {
                rule: "MEMBER_PRINCIPAL_AMBIGUOUS".into(),
            });
        }
        match members.first() {
            Some(model) => {
                let mut member = OrganizationMemberMapper::to_domain(model)?;
                Self::hydrate_member_roles_with_connection(db, &mut member).await?;
                Ok(Some(member))
            }
            None => Ok(None),
        }
    }
}

#[async_trait]
impl OrganizationMemberReadRepository for OrganizationMemberReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationMember>, DomainError> {
        debug!("Finding organization member by ID: {}", id);

        let member = OrganizationMembers::find_by_id(*id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match member {
            Some(model) => {
                let mut domain = OrganizationMemberMapper::to_domain(&model)?;
                Self::hydrate_member_roles_with_connection(self.db.as_ref(), &mut domain).await?;
                Ok(Some(domain))
            }
            None => Ok(None),
        }
    }

    async fn find_by_organization_and_user(
        &self,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        self.find_by_organization_and_user_scoped(organization_id, user_id)
            .await
    }

    async fn find_by_organization_issuer_and_user(
        &self,
        organization_id: &Uuid,
        issuer: &str,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        self.find_by_organization_issuer_and_user_scoped(organization_id, issuer, user_id)
            .await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        self.find_by_organization_scoped(organization_id, page, page_size)
            .await
    }

    async fn find_by_user(&self, user_id: &Uuid) -> Result<Vec<OrganizationMember>, DomainError> {
        debug!("Finding organization members by user: {}", user_id);

        let members = OrganizationMembers::find()
            .filter(organization_members::Column::UserId.eq(*user_id))
            .order_by(organization_members::Column::CreatedAt, Order::Desc)
            .all(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        let mut result = Vec::new();
        for model in members {
            result.push(OrganizationMemberMapper::to_domain(&model)?);
        }
        Ok(result)
    }

    async fn find_by_organization_and_status(
        &self,
        organization_id: &Uuid,
        status: &MemberStatus,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        self.find_by_organization_and_status_scoped(organization_id, status)
            .await
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.count_by_organization_scoped(organization_id).await
    }

    async fn count_active_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        self.count_active_by_organization_scoped(organization_id)
            .await
    }

    async fn has_other_active_owner(
        &self,
        organization_id: &Uuid,
        excluded_user_id: &Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError> {
        self.has_other_active_owner_scoped(organization_id, excluded_user_id, excluded_issuer)
            .await
    }
}

impl OrganizationMemberReadRepositoryImpl {
    async fn find_by_organization_and_user_scoped(
        &self,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        debug!(
            "Finding organization member by org {} and user {}",
            organization_id, user_id
        );
        if organization_id.is_nil() {
            return Ok(None);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let found = Self::find_by_organization_and_user_with_connection(
            scoped.transaction(),
            organization_id,
            user_id,
        )
        .await;
        super::organization_repository::finish_org_txn(scoped, found).await
    }

    async fn find_by_organization_issuer_and_user_scoped(
        &self,
        organization_id: &Uuid,
        issuer: &str,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        debug!(
            "Finding organization member by org {}, issuer {}, user {}",
            organization_id, issuer, user_id
        );
        if organization_id.is_nil() {
            return Ok(None);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let found = Self::find_by_organization_issuer_and_user_with_connection(
            scoped.transaction(),
            organization_id,
            issuer,
            user_id,
        )
        .await;
        super::organization_repository::finish_org_txn(scoped, found).await
    }

    async fn find_by_organization_scoped(
        &self,
        organization_id: &Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        debug!(
            "Finding organization members by organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let members = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .order_by(organization_members::Column::CreatedAt, Order::Desc)
            .order_by(organization_members::Column::Id, Order::Asc)
            .paginate(scoped.transaction(), u64::from(page_size))
            .fetch_page(u64::from(page))
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let members = super::organization_repository::finish_org_txn(scoped, members).await?;

        let mut result = Vec::new();
        for model in members {
            result.push(OrganizationMemberMapper::to_domain(&model)?);
        }
        Ok(result)
    }

    async fn find_by_organization_and_status_scoped(
        &self,
        organization_id: &Uuid,
        status: &MemberStatus,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        debug!(
            "Finding organization members by org {} and status {:?}",
            organization_id, status
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }

        let status_str = match status {
            MemberStatus::Pending => "pending",
            MemberStatus::Active => "active",
            MemberStatus::Suspended => "suspended",
        };

        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let members = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .filter(organization_members::Column::Status.eq(status_str))
            .order_by(organization_members::Column::CreatedAt, Order::Desc)
            .all(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let members = super::organization_repository::finish_org_txn(scoped, members).await?;

        let mut result = Vec::new();
        for model in members {
            result.push(OrganizationMemberMapper::to_domain(&model)?);
        }
        Ok(result)
    }

    async fn count_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!("Counting members in organization: {}", organization_id);
        if organization_id.is_nil() {
            return Ok(0);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::organization_repository::finish_org_txn(scoped, count).await?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }

    async fn count_active_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        debug!(
            "Counting active members in organization: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(0);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .filter(organization_members::Column::Status.eq("active"))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::organization_repository::finish_org_txn(scoped, count).await?;

        i64::try_from(count).map_err(|e| DomainError::internal_error(&e.to_string()))
    }

    async fn has_other_active_owner_scoped(
        &self,
        organization_id: &Uuid,
        excluded_user_id: &Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError> {
        if organization_id.is_nil() {
            return Ok(false);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let has_other = Self::has_other_active_owner_with_connection(
            scoped.transaction(),
            *organization_id,
            *excluded_user_id,
            excluded_issuer,
        )
        .await;
        super::organization_repository::finish_org_txn(scoped, has_other).await
    }
}

/// Write repository implementation
#[derive(Clone)]
pub struct OrganizationMemberWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl OrganizationMemberWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Inserts or updates an organization member on `db`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the lookup, insert, or update fails, or if `status` is not a
    /// recognized [`MemberStatus`].
    pub async fn save_with_connection<C>(
        db: &C,
        member: &OrganizationMember,
    ) -> Result<OrganizationMember, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = if let Some(id) = member.id {
            OrganizationMembers::find_by_id(id)
                .one(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
                .is_some()
        } else {
            false
        };

        let active_model = OrganizationMemberMapper::to_active_model(member);
        if exists {
            let result = active_model
                .save(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            let saved_model = super::model_after_persist(result)?;

            OrganizationMemberMapper::to_domain(&saved_model)
        } else {
            let result = active_model
                .insert(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            OrganizationMemberMapper::to_domain(&result)
        }
    }

    /// Deletes the organization member identified by `id`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the delete fails or no row was affected.
    pub async fn delete_by_id_with_connection<C>(db: &C, id: &Uuid) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        let result = OrganizationMembers::delete_by_id(*id)
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "OrganizationMember",
                &id.to_string(),
            ));
        }

        Ok(())
    }

    /// Deletes all members of `organization_id`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the delete fails.
    pub async fn delete_by_organization_with_connection<C>(
        db: &C,
        organization_id: &Uuid,
    ) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        OrganizationMembers::delete_many()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        Ok(())
    }
    async fn is_member_scoped(
        &self,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<bool, DomainError> {
        debug!(
            "Checking if user {} is member of org {}",
            user_id, organization_id
        );
        if organization_id.is_nil() {
            return Ok(false);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let count = OrganizationMembers::find()
            .filter(organization_members::Column::OrganizationId.eq(*organization_id))
            .filter(organization_members::Column::UserId.eq(*user_id))
            .count(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::organization_repository::finish_org_txn(scoped, count).await?;

        Ok(count > 0)
    }

    async fn save_scoped(
        &self,
        member: &OrganizationMember,
    ) -> Result<OrganizationMember, DomainError> {
        debug!(
            "Saving organization member with user id: {:?} for org {}",
            member.user_id, member.organization_id
        );
        let scoped = super::organization_repository::begin_org_read_txn(
            self.db.as_ref(),
            member.organization_id,
        )
        .await?;
        let saved = Self::save_with_connection(scoped.transaction(), member).await;
        super::organization_repository::finish_org_txn(scoped, saved).await
    }

    async fn delete_by_organization_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<(), DomainError> {
        debug!(
            "Deleting organization members by organization: {}",
            organization_id
        );
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let deleted =
            Self::delete_by_organization_with_connection(scoped.transaction(), organization_id)
                .await;
        super::organization_repository::finish_org_txn(scoped, deleted).await
    }
}

#[async_trait]
impl OrganizationMemberWriteRepository for OrganizationMemberWriteRepositoryImpl {
    async fn is_member(&self, organization_id: &Uuid, user_id: &Uuid) -> Result<bool, DomainError> {
        self.is_member_scoped(organization_id, user_id).await
    }

    async fn save(&self, member: &OrganizationMember) -> Result<OrganizationMember, DomainError> {
        self.save_scoped(member).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        debug!("Deleting organization member by ID: {}", id);
        Self::delete_by_id_with_connection(self.db.as_ref(), id).await
    }

    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError> {
        self.delete_by_organization_scoped(organization_id).await
    }
}

/// Combined delegating repository
#[derive(Clone)]
pub struct OrganizationMemberRepositoryImpl {
    read_repo: Arc<dyn OrganizationMemberReadRepository>,
    write_repo: Arc<dyn OrganizationMemberWriteRepository>,
}

impl OrganizationMemberRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn OrganizationMemberReadRepository>,
        write_repo: Arc<dyn OrganizationMemberWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl OrganizationMemberReadRepository for OrganizationMemberRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<OrganizationMember>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_organization_and_user(
        &self,
        organization_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        self.read_repo
            .find_by_organization_and_user(organization_id, user_id)
            .await
    }

    async fn find_by_organization_issuer_and_user(
        &self,
        organization_id: &Uuid,
        issuer: &str,
        user_id: &Uuid,
    ) -> Result<Option<OrganizationMember>, DomainError> {
        self.read_repo
            .find_by_organization_issuer_and_user(organization_id, issuer, user_id)
            .await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        self.read_repo
            .find_by_organization(organization_id, page, page_size)
            .await
    }

    async fn find_by_user(&self, user_id: &Uuid) -> Result<Vec<OrganizationMember>, DomainError> {
        self.read_repo.find_by_user(user_id).await
    }

    async fn find_by_organization_and_status(
        &self,
        organization_id: &Uuid,
        status: &MemberStatus,
    ) -> Result<Vec<OrganizationMember>, DomainError> {
        self.read_repo
            .find_by_organization_and_status(organization_id, status)
            .await
    }

    async fn count_by_organization(&self, organization_id: &Uuid) -> Result<i64, DomainError> {
        self.read_repo.count_by_organization(organization_id).await
    }

    async fn count_active_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<i64, DomainError> {
        self.read_repo
            .count_active_by_organization(organization_id)
            .await
    }

    async fn has_other_active_owner(
        &self,
        organization_id: &Uuid,
        excluded_user_id: &Uuid,
        excluded_issuer: &str,
    ) -> Result<bool, DomainError> {
        self.read_repo
            .has_other_active_owner(organization_id, excluded_user_id, excluded_issuer)
            .await
    }
}

#[async_trait]
impl OrganizationMemberWriteRepository for OrganizationMemberRepositoryImpl {
    async fn is_member(&self, organization_id: &Uuid, user_id: &Uuid) -> Result<bool, DomainError> {
        self.write_repo.is_member(organization_id, user_id).await
    }

    async fn save(&self, member: &OrganizationMember) -> Result<OrganizationMember, DomainError> {
        self.write_repo.save(member).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete_by_id(id).await
    }

    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError> {
        self.write_repo
            .delete_by_organization(organization_id)
            .await
    }
}

impl OrganizationMemberRepository for OrganizationMemberRepositoryImpl {}

#[cfg(test)]
mod scoped_rls_tests {
    use super::{
        organization_members, OrganizationMemberReadRepositoryImpl,
        OrganizationMemberWriteRepositoryImpl,
    };
    use chrono::Utc;
    use hive_domain::entity::MemberStatus;
    use hive_domain::port::repository::{
        OrganizationMemberReadRepository, OrganizationMemberWriteRepository,
    };
    use sea_orm::{DbBackend, MockDatabase, MockExecResult};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    fn tenant_row(org: Uuid) -> Vec<BTreeMap<String, sea_orm::Value>> {
        vec![BTreeMap::from([(
            "tenant_scope".to_owned(),
            sea_orm::Value::from(org.to_string()),
        )])]
    }

    fn sample_member_row(org: Uuid, uid: Uuid, mid: Uuid) -> organization_members::Model {
        let now = Utc::now();
        organization_members::Model {
            id: mid,
            organization_id: org,
            user_id: uid,
            issuer: "https://iam.test".into(),
            status: "active".into(),
            invited_by_user_id: Some(uid),
            invited_at: Some(now),
            joined_at: Some(now),
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn member_read_repo_scopes_all_org_queries() -> Result<(), Box<dyn std::error::Error>> {
        let (org, uid, mid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let m_row = sample_member_row(org, uid, mid);
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let one = vec![BTreeMap::from([(
            "1".to_owned(),
            sea_orm::Value::from(1_i32),
        )])];
        let read_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant_row(org)])
            .append_query_results([Vec::<organization_members::Model>::new()])
            .append_query_results([tenant_row(org)])
            .append_query_results([Vec::<organization_members::Model>::new()])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![m_row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![m_row]])
            .append_query_results([tenant_row(org)])
            .append_query_results([cnt.clone()])
            .append_query_results([tenant_row(org)])
            .append_query_results([cnt])
            .append_query_results([tenant_row(org)])
            .append_query_results([one])
            .into_connection();
        let r = OrganizationMemberReadRepositoryImpl::new(Arc::new(read_db));
        assert!(r
            .find_by_organization_and_user(&Uuid::nil(), &uid)
            .await?
            .is_none());
        assert!(r.find_by_organization_and_user(&org, &uid).await?.is_none());
        assert!(r
            .find_by_organization_issuer_and_user(&Uuid::nil(), "https://iam.test", &uid)
            .await?
            .is_none());
        assert!(r
            .find_by_organization_issuer_and_user(&org, "https://iam.test", &uid)
            .await?
            .is_none());
        assert!(matches!(
            r.find_by_organization(&Uuid::nil(), 0, 10)
                .await?
                .as_slice(),
            []
        ));
        assert_eq!(r.find_by_organization(&org, 0, 10).await?.len(), 1);
        assert!(matches!(
            r.find_by_organization_and_status(&Uuid::nil(), &MemberStatus::Active)
                .await?
                .as_slice(),
            []
        ));
        assert_eq!(
            r.find_by_organization_and_status(&org, &MemberStatus::Active)
                .await?
                .len(),
            1
        );
        assert_eq!(r.count_by_organization(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_by_organization(&org).await?, 1);
        assert_eq!(r.count_active_by_organization(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_active_by_organization(&org).await?, 1);
        assert!(
            !r.has_other_active_owner(&Uuid::nil(), &uid, "https://iam.test")
                .await?
        );
        assert!(
            r.has_other_active_owner(&org, &uid, "https://iam.test")
                .await?
        );
        Ok(())
    }

    #[tokio::test]
    async fn member_write_repo_scopes_all_org_queries() -> Result<(), Box<dyn std::error::Error>> {
        let (org, uid, mid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let m_row = sample_member_row(org, uid, mid);
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let domain = super::OrganizationMemberMapper::to_domain(&m_row)?;
        let write_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant_row(org)])
            .append_query_results([cnt])
            .append_query_results([tenant_row(org)])
            .append_query_results([Vec::<organization_members::Model>::new()])
            .append_query_results([vec![m_row]])
            .append_query_results([tenant_row(org)])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .into_connection();
        let w = OrganizationMemberWriteRepositoryImpl::new(Arc::new(write_db));
        assert!(!w.is_member(&Uuid::nil(), &uid).await?);
        assert!(w.is_member(&org, &uid).await?);
        assert_eq!(w.save(&domain).await?.organization_id, org);
        w.delete_by_organization(&org).await?;
        Ok(())
    }
}
