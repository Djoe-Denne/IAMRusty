//! `RolePermissionRepository` `SeaORM` implementation

use async_trait::async_trait;
use hive_domain::entity::{
    permission::{Permission, PermissionLevel},
    resource::Resource,
    RolePermission,
};
use hive_domain::port::repository::{
    RolePermissionReadRepository, RolePermissionRepository, RolePermissionWriteRepository,
};
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    QueryFilter,
};
use std::str::FromStr;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{prelude::RolePermissions as OrganizationRolePermissions, role_permissions};

pub struct RolePermissionMapper;

impl RolePermissionMapper {
    /// Maps a persisted role-permission row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `permission_id` is not a valid [`PermissionLevel`].
    pub fn to_domain(model: role_permissions::Model) -> Result<RolePermission, DomainError> {
        let level = PermissionLevel::from_str(model.permission_id.as_str())?;
        Ok(RolePermission::new(
            Some(model.id),
            Some(model.name.clone()),
            model.organization_id,
            &Permission::new(level, None, Some(model.created_at)),
            &Resource::new(model.resource_id, None, Some(model.created_at)),
            Some(model.created_at),
        ))
    }

    /// Builds a `SeaORM` active model from a domain role-permission.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `created_at` is missing after persist.
    pub fn to_active_model(
        role_permission: &RolePermission,
    ) -> Result<role_permissions::ActiveModel, DomainError> {
        let created_at = role_permission.created_at.ok_or_else(|| {
            DomainError::internal_error("role_permission missing created_at after persist")
        })?;
        Ok(role_permissions::ActiveModel {
            id: ActiveValue::Set(role_permission.id.unwrap_or_else(Uuid::new_v4)),
            organization_id: ActiveValue::Set(role_permission.organization_id),
            permission_id: ActiveValue::Set(role_permission.permission.level.to_str().to_string()),
            resource_id: ActiveValue::Set(role_permission.resource.name.clone()),
            description: ActiveValue::Set(role_permission.resource.description.clone()),
            created_at: ActiveValue::Set(created_at),
            name: ActiveValue::Set(role_permission.name.clone().unwrap_or_default()),
        })
    }
}

/// Read repository
#[derive(Clone)]
pub struct RolePermissionReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl RolePermissionReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Loads persisted role-permissions for `organization_id` that match `role_permissions`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the database query fails.
    pub async fn find_by_organization_roles_with_connection<C>(
        db: &C,
        organization_id: &Uuid,
        role_permissions: &[RolePermission],
    ) -> Result<Vec<RolePermission>, DomainError>
    where
        C: ConnectionTrait,
    {
        let role_permissions = OrganizationRolePermissions::find()
            .filter(role_permissions::Column::OrganizationId.eq(*organization_id))
            .filter(
                role_permissions::Column::ResourceId.is_in(
                    role_permissions
                        .iter()
                        .map(|role| role.resource.name.clone()),
                ),
            )
            .filter(
                role_permissions::Column::PermissionId.is_in(
                    role_permissions
                        .iter()
                        .map(|role| role.permission.level.to_str().to_string()),
                ),
            )
            .all(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        role_permissions
            .into_iter()
            .map(RolePermissionMapper::to_domain)
            .collect()
    }
}

#[async_trait]
impl RolePermissionReadRepository for RolePermissionReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<RolePermission>, DomainError> {
        debug!("Finding role permission by ID: {}", id);

        let role_permission = OrganizationRolePermissions::find()
            .filter(role_permissions::Column::Id.eq(*id))
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        role_permission
            .map(RolePermissionMapper::to_domain)
            .transpose()
    }

    async fn find_by_organization_role(
        &self,
        organization_id: &Uuid,
        resource_type: &str,
        permission: &str,
    ) -> Result<Option<RolePermission>, DomainError> {
        self.find_by_org_role_scoped(organization_id, resource_type, permission)
            .await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<RolePermission>, DomainError> {
        self.find_by_org_scoped(organization_id).await
    }

    async fn find_by_organization_roles(
        &self,
        organization_id: &Uuid,
        role_permissions: &[RolePermission],
    ) -> Result<Vec<RolePermission>, DomainError> {
        self.find_by_org_roles_scoped(organization_id, role_permissions)
            .await
    }
}

impl RolePermissionReadRepositoryImpl {
    async fn find_by_org_role_scoped(
        &self,
        organization_id: &Uuid,
        resource_type: &str,
        permission: &str,
    ) -> Result<Option<RolePermission>, DomainError> {
        debug!("Finding role permissions by organization ID: {} and resource type: {} and permission ID: {}", organization_id, resource_type, permission);
        if organization_id.is_nil() {
            return Ok(None);
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let role_permissions = OrganizationRolePermissions::find()
            .filter(role_permissions::Column::OrganizationId.eq(*organization_id))
            .filter(role_permissions::Column::ResourceId.eq(resource_type))
            .filter(role_permissions::Column::PermissionId.eq(permission))
            .all(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = super::organization_repository::finish_org_txn(scoped, role_permissions).await?;

        rows.into_iter()
            .next()
            .map(RolePermissionMapper::to_domain)
            .transpose()
    }

    async fn find_by_org_scoped(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<RolePermission>, DomainError> {
        debug!(
            "Finding role permissions by organization ID: {}",
            organization_id
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let role_permissions = OrganizationRolePermissions::find()
            .filter(role_permissions::Column::OrganizationId.eq(*organization_id))
            .all(scoped.transaction())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = super::organization_repository::finish_org_txn(scoped, role_permissions).await?;

        rows.into_iter()
            .map(RolePermissionMapper::to_domain)
            .collect()
    }

    async fn find_by_org_roles_scoped(
        &self,
        organization_id: &Uuid,
        role_permissions: &[RolePermission],
    ) -> Result<Vec<RolePermission>, DomainError> {
        debug!(
            "Finding role permissions by organization ID: {} and role permissions: {:?}",
            organization_id, role_permissions
        );
        if organization_id.is_nil() {
            return Ok(Vec::new());
        }
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let result = Self::find_by_organization_roles_with_connection(
            scoped.transaction(),
            organization_id,
            role_permissions,
        )
        .await;
        super::organization_repository::finish_org_txn(scoped, result).await
    }
}

/// Write repository
#[derive(Clone)]
pub struct RolePermissionWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl RolePermissionWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Inserts or updates a role-permission on `db`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the lookup, insert, or update fails, or if a required
    /// column is unset after persist.
    pub async fn save_with_connection<C>(
        db: &C,
        _organization_id: &Uuid,
        role_permission: &RolePermission,
    ) -> Result<RolePermission, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = if let Some(id) = role_permission.id {
            OrganizationRolePermissions::find_by_id(id)
                .one(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
                .is_some()
        } else {
            false
        };

        let active_model = RolePermissionMapper::to_active_model(role_permission)?;
        if exists {
            let result = active_model
                .save(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            let saved_model = super::model_after_persist(result)?;

            RolePermissionMapper::to_domain(saved_model)
        } else {
            let result = active_model
                .insert(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            RolePermissionMapper::to_domain(result)
        }
    }

    /// Deletes all role-permissions for `organization_id`.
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
        OrganizationRolePermissions::delete_many()
            .filter(role_permissions::Column::OrganizationId.eq(*organization_id))
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        Ok(())
    }
}

#[async_trait]
impl RolePermissionWriteRepository for RolePermissionWriteRepositoryImpl {
    async fn save(
        &self,
        organization_id: &Uuid,
        role_permission: &RolePermission,
    ) -> Result<RolePermission, DomainError> {
        self.save_scoped(organization_id, role_permission).await
    }

    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError> {
        self.delete_by_org_scoped(organization_id).await
    }
}

impl RolePermissionWriteRepositoryImpl {
    async fn save_scoped(
        &self,
        organization_id: &Uuid,
        role_permission: &RolePermission,
    ) -> Result<RolePermission, DomainError> {
        debug!(
            "Saving role permission with {} for organization {}",
            role_permission.name.as_deref().unwrap_or("Unknown"),
            organization_id
        );
        let scoped =
            super::organization_repository::begin_org_read_txn(self.db.as_ref(), *organization_id)
                .await?;
        let saved =
            Self::save_with_connection(scoped.transaction(), organization_id, role_permission)
                .await;
        super::organization_repository::finish_org_txn(scoped, saved).await
    }

    async fn delete_by_org_scoped(&self, organization_id: &Uuid) -> Result<(), DomainError> {
        debug!(
            "Deleting role permissions by organization ID: {}",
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

/// Combined delegator
#[derive(Clone)]
pub struct RolePermissionRepositoryImpl {
    read_repo: Arc<dyn RolePermissionReadRepository>,
    write_repo: Arc<dyn RolePermissionWriteRepository>,
}

impl RolePermissionRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn RolePermissionReadRepository>,
        write_repo: Arc<dyn RolePermissionWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl RolePermissionReadRepository for RolePermissionRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<RolePermission>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_organization_role(
        &self,
        organization_id: &Uuid,
        resource_type: &str,
        permission: &str,
    ) -> Result<Option<RolePermission>, DomainError> {
        self.read_repo
            .find_by_organization_role(organization_id, resource_type, permission)
            .await
    }

    async fn find_by_organization_roles(
        &self,
        organization_id: &Uuid,
        role_permissions: &[RolePermission],
    ) -> Result<Vec<RolePermission>, DomainError> {
        self.read_repo
            .find_by_organization_roles(organization_id, role_permissions)
            .await
    }

    async fn find_by_organization(
        &self,
        organization_id: &Uuid,
    ) -> Result<Vec<RolePermission>, DomainError> {
        self.read_repo.find_by_organization(organization_id).await
    }
}

#[async_trait]
impl RolePermissionWriteRepository for RolePermissionRepositoryImpl {
    async fn save(
        &self,
        organization_id: &Uuid,
        role_permission: &RolePermission,
    ) -> Result<RolePermission, DomainError> {
        self.write_repo.save(organization_id, role_permission).await
    }

    async fn delete_by_organization(&self, organization_id: &Uuid) -> Result<(), DomainError> {
        self.write_repo
            .delete_by_organization(organization_id)
            .await
    }
}

impl RolePermissionRepository for RolePermissionRepositoryImpl {}

#[cfg(test)]
mod scoped_rls_tests {
    use super::{
        role_permissions, RolePermissionReadRepositoryImpl, RolePermissionWriteRepositoryImpl,
    };
    use chrono::Utc;
    use hive_domain::port::repository::{
        RolePermissionReadRepository, RolePermissionWriteRepository,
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

    #[tokio::test]
    async fn role_permission_repos_scope_org_reads_and_writes(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let org = Uuid::new_v4();
        let rid = Uuid::new_v4();
        let now = Utc::now();
        let row = role_permissions::Model {
            id: rid,
            organization_id: org,
            name: "org:admin".into(),
            resource_id: "organization".into(),
            permission_id: "admin".into(),
            description: None,
            created_at: now,
        };
        let domain = super::RolePermissionMapper::to_domain(row.clone())?;
        let read_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![row.clone()]])
            .append_query_results([tenant_row(org)])
            .append_query_results([vec![row.clone()]])
            .into_connection();
        let r = RolePermissionReadRepositoryImpl::new(Arc::new(read_db));
        assert!(r
            .find_by_organization_role(&Uuid::nil(), "organization", "admin")
            .await?
            .is_none());
        assert_eq!(
            r.find_by_organization_role(&org, "organization", "admin")
                .await?
                .and_then(|x| x.id),
            Some(rid)
        );
        assert!(matches!(
            r.find_by_organization(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(r.find_by_organization(&org).await?.len(), 1);
        assert!(matches!(
            r.find_by_organization_roles(&Uuid::nil(), &[])
                .await?
                .as_slice(),
            []
        ));
        assert_eq!(
            r.find_by_organization_roles(&org, std::slice::from_ref(&domain))
                .await?
                .len(),
            1
        );

        let write_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([tenant_row(org)])
            .append_query_results([Vec::<role_permissions::Model>::new()])
            .append_query_results([vec![row]])
            .append_query_results([tenant_row(org)])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .into_connection();
        let w = RolePermissionWriteRepositoryImpl::new(Arc::new(write_db));
        assert_eq!(w.save(&org, &domain).await?.id, Some(rid));
        w.delete_by_organization(&org).await?;
        Ok(())
    }
}
