use async_trait::async_trait;
use chrono::Utc;
use manifesto_domain::entity::ProjectMember;
use manifesto_domain::port::{
    MemberReadRepository, MemberRepository, MemberWriteRepository,
    ProjectMemberRolePermissionReadRepository,
};
use manifesto_domain::value_objects::MemberSource;
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use super::entity::{prelude::ProjectMembers, project_members};
use super::project_member_role_permission_repository::ProjectMemberRolePermissionReadRepositoryImpl;

pub struct MemberMapper;

impl MemberMapper {
    /// Map a `SeaORM` member row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `model.source` is not a recognized member source.
    pub fn to_domain(model: project_members::Model) -> Result<ProjectMember, DomainError> {
        Ok(ProjectMember {
            id: model.id,
            project_id: model.project_id,
            user_id: model.user_id,
            source: MemberSource::from_str(&model.source)?,
            added_by: model.added_by,
            added_at: model.added_at.naive_utc().and_utc(),
            removed_at: model.removed_at.map(|dt| dt.naive_utc().and_utc()),
            removal_reason: model.removal_reason,
            grace_period_ends_at: model
                .grace_period_ends_at
                .map(|dt| dt.naive_utc().and_utc()),
            last_access_at: model.last_access_at.map(|dt| dt.naive_utc().and_utc()),
            is_owner: model.is_owner,
            role_permissions: Vec::new(), // Will be loaded separately
        })
    }

    #[must_use]
    pub fn to_active_model(member: &ProjectMember) -> project_members::ActiveModel {
        project_members::ActiveModel {
            id: ActiveValue::Set(member.id),
            project_id: ActiveValue::Set(member.project_id),
            user_id: ActiveValue::Set(member.user_id),
            source: ActiveValue::Set(member.source.as_str().to_string()),
            added_by: ActiveValue::Set(member.added_by),
            added_at: ActiveValue::Set(member.added_at.into()),
            removed_at: ActiveValue::Set(member.removed_at.map(std::convert::Into::into)),
            removal_reason: ActiveValue::Set(member.removal_reason.clone()),
            grace_period_ends_at: ActiveValue::Set(
                member.grace_period_ends_at.map(std::convert::Into::into),
            ),
            last_access_at: ActiveValue::Set(member.last_access_at.map(std::convert::Into::into)),
            is_owner: ActiveValue::Set(member.is_owner),
        }
    }
}

#[derive(Clone)]
pub struct MemberReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
    pmrp_repo: Arc<ProjectMemberRolePermissionReadRepositoryImpl>,
}

impl MemberReadRepositoryImpl {
    #[must_use]
    pub const fn new(
        db: Arc<DatabaseConnection>,
        pmrp_repo: Arc<ProjectMemberRolePermissionReadRepositoryImpl>,
    ) -> Self {
        Self { db, pmrp_repo }
    }

    async fn load_with_permissions(
        &self,
        mut member: ProjectMember,
    ) -> Result<ProjectMember, DomainError> {
        let role_permissions = self.pmrp_repo.find_by_member(&member.id).await?;
        member.role_permissions = role_permissions;
        Ok(member)
    }
}

use super::project_repository::finish_rls_txn as finish_project_read;

#[async_trait]
impl MemberReadRepository for MemberReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ProjectMember>, DomainError> {
        let member = ProjectMembers::find_by_id(*id)
            .one(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        match member {
            Some(model) => {
                let member = MemberMapper::to_domain(model)?;
                Ok(Some(self.load_with_permissions(member).await?))
            }
            None => Ok(None),
        }
    }

    async fn find_by_project(&self, project_id: &Uuid) -> Result<Vec<ProjectMember>, DomainError> {
        if project_id.is_nil() {
            return Ok(Vec::new());
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let members = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .all(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = finish_project_read(txn, members).await?;

        let mut result = Vec::new();
        for model in rows {
            let member = MemberMapper::to_domain(model)?;
            result.push(self.load_with_permissions(member).await?);
        }
        Ok(result)
    }

    async fn find_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.find_by_project_and_user_scoped(project_id, user_id)
            .await
    }

    async fn find_active_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        if project_id.is_nil() {
            return Ok(None);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let member = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::UserId.eq(*user_id))
            .filter(project_members::Column::RemovedAt.is_null())
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let member = finish_project_read(txn, member).await?;

        match member {
            Some(model) => {
                let member = MemberMapper::to_domain(model)?;
                Ok(Some(self.load_with_permissions(member).await?))
            }
            None => Ok(None),
        }
    }

    async fn find_restorable_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.find_restorable_scoped(project_id, user_id).await
    }

    async fn find_active_owner(
        &self,
        project_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.find_active_owner_scoped(project_id).await
    }

    async fn list_with_filters(
        &self,
        project_id: &Uuid,
        source: Option<MemberSource>,
        active_only: bool,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<ProjectMember>, DomainError> {
        self.list_with_filters_scoped(project_id, source, active_only, page, page_size)
            .await
    }

    async fn count_active(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        self.count_active_scoped(project_id).await
    }
}

impl MemberReadRepositoryImpl {
    async fn find_by_project_and_user_scoped(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        if let Some(active) = self
            .find_active_by_project_and_user(project_id, user_id)
            .await?
        {
            return Ok(Some(active));
        }
        if project_id.is_nil() {
            return Ok(None);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let member = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::UserId.eq(*user_id))
            .order_by_desc(project_members::Column::AddedAt)
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let member = finish_project_read(txn, member).await?;

        match member {
            Some(model) => {
                let member = MemberMapper::to_domain(model)?;
                Ok(Some(self.load_with_permissions(member).await?))
            }
            None => Ok(None),
        }
    }

    async fn find_restorable_scoped(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        if project_id.is_nil() {
            return Ok(None);
        }
        let now = Utc::now();
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let member = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::UserId.eq(*user_id))
            .filter(project_members::Column::RemovedAt.is_not_null())
            .filter(project_members::Column::GracePeriodEndsAt.gt(now))
            .order_by_desc(project_members::Column::RemovedAt)
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let member = finish_project_read(txn, member).await?;

        match member {
            Some(model) => {
                let member = MemberMapper::to_domain(model)?;
                Ok(Some(self.load_with_permissions(member).await?))
            }
            None => Ok(None),
        }
    }

    async fn find_active_owner_scoped(
        &self,
        project_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        if project_id.is_nil() {
            return Ok(None);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let member = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::RemovedAt.is_null())
            .filter(project_members::Column::IsOwner.eq(true))
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let member = finish_project_read(txn, member).await?;

        match member {
            Some(model) => {
                let member = MemberMapper::to_domain(model)?;
                Ok(Some(self.load_with_permissions(member).await?))
            }
            None => Ok(None),
        }
    }

    async fn list_with_filters_scoped(
        &self,
        project_id: &Uuid,
        source: Option<MemberSource>,
        active_only: bool,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<ProjectMember>, DomainError> {
        if project_id.is_nil() {
            return Ok(Vec::new());
        }
        let query = ProjectMembers::find();
        let mut conditions =
            Condition::all().add(project_members::Column::ProjectId.eq(*project_id));

        if let Some(src) = source {
            conditions = conditions.add(project_members::Column::Source.eq(src.as_str()));
        }

        if active_only {
            conditions = conditions.add(project_members::Column::RemovedAt.is_null());
        }

        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let members = query
            .filter(conditions)
            .paginate(&txn, u64::from(page_size))
            .fetch_page(u64::from(page))
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = finish_project_read(txn, members).await?;

        let mut result = Vec::new();
        for model in rows {
            let member = MemberMapper::to_domain(model)?;
            result.push(self.load_with_permissions(member).await?);
        }
        Ok(result)
    }

    async fn count_active_scoped(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        if project_id.is_nil() {
            return Ok(0);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let count = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::RemovedAt.is_null())
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = finish_project_read(txn, count).await?;

        i64::try_from(count)
            .map_err(|_| DomainError::internal_error("active member count does not fit in i64"))
    }
}

#[derive(Clone)]
pub struct MemberWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
    pmrp_repo: Arc<ProjectMemberRolePermissionReadRepositoryImpl>,
}

impl MemberWriteRepositoryImpl {
    #[must_use]
    pub const fn new(
        db: Arc<DatabaseConnection>,
        pmrp_repo: Arc<ProjectMemberRolePermissionReadRepositoryImpl>,
    ) -> Self {
        Self { db, pmrp_repo }
    }

    async fn load_with_permissions(
        &self,
        mut member: ProjectMember,
    ) -> Result<ProjectMember, DomainError> {
        let role_permissions = self.pmrp_repo.find_by_member(&member.id).await?;
        member.role_permissions = role_permissions;
        Ok(member)
    }

    /// Persist a member using an existing connection.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query, insert, or update fails, or if mapping the row fails.
    pub async fn save_with_connection<C>(
        db: &C,
        member: &ProjectMember,
    ) -> Result<ProjectMember, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = ProjectMembers::find_by_id(member.id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?
            .is_some();

        let active_model = MemberMapper::to_active_model(member);
        let model = if exists {
            active_model
                .update(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
        } else {
            active_model
                .insert(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
        };
        MemberMapper::to_domain(model)
    }
    async fn save_scoped(&self, member: &ProjectMember) -> Result<ProjectMember, DomainError> {
        let txn =
            super::project_repository::begin_project_read_txn(self.db.as_ref(), member.project_id)
                .await?;
        let saved = Self::save_with_connection(&txn, member).await;
        let member = finish_project_read(txn, saved).await?;
        self.load_with_permissions(member).await
    }

    async fn exists_by_project_and_user_scoped(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<bool, DomainError> {
        if project_id.is_nil() {
            return Ok(false);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let count = ProjectMembers::find()
            .filter(project_members::Column::ProjectId.eq(*project_id))
            .filter(project_members::Column::UserId.eq(*user_id))
            .filter(project_members::Column::RemovedAt.is_null())
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = finish_project_read(txn, count).await?;

        Ok(count > 0)
    }
}

#[async_trait]
impl MemberWriteRepository for MemberWriteRepositoryImpl {
    async fn save(&self, member: &ProjectMember) -> Result<ProjectMember, DomainError> {
        self.save_scoped(member).await
    }

    async fn delete(&self, id: &Uuid) -> Result<(), DomainError> {
        let result = ProjectMembers::delete_by_id(*id)
            .exec(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "ProjectMember",
                &id.to_string(),
            ));
        }

        Ok(())
    }

    async fn exists_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<bool, DomainError> {
        self.exists_by_project_and_user_scoped(project_id, user_id)
            .await
    }
}

#[derive(Clone)]
pub struct MemberRepositoryImpl {
    read_repo: Arc<dyn MemberReadRepository>,
    write_repo: Arc<dyn MemberWriteRepository>,
}

impl MemberRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn MemberReadRepository>,
        write_repo: Arc<dyn MemberWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl MemberReadRepository for MemberRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ProjectMember>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_project(&self, project_id: &Uuid) -> Result<Vec<ProjectMember>, DomainError> {
        self.read_repo.find_by_project(project_id).await
    }

    async fn find_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.read_repo
            .find_by_project_and_user(project_id, user_id)
            .await
    }

    async fn find_active_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.read_repo
            .find_active_by_project_and_user(project_id, user_id)
            .await
    }

    async fn find_restorable_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.read_repo
            .find_restorable_by_project_and_user(project_id, user_id)
            .await
    }

    async fn find_active_owner(
        &self,
        project_id: &Uuid,
    ) -> Result<Option<ProjectMember>, DomainError> {
        self.read_repo.find_active_owner(project_id).await
    }

    async fn list_with_filters(
        &self,
        project_id: &Uuid,
        source: Option<MemberSource>,
        active_only: bool,
        page: u32,
        page_size: u32,
    ) -> Result<Vec<ProjectMember>, DomainError> {
        self.read_repo
            .list_with_filters(project_id, source, active_only, page, page_size)
            .await
    }

    async fn count_active(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        self.read_repo.count_active(project_id).await
    }
}

#[async_trait]
impl MemberWriteRepository for MemberRepositoryImpl {
    async fn save(&self, member: &ProjectMember) -> Result<ProjectMember, DomainError> {
        self.write_repo.save(member).await
    }

    async fn delete(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete(id).await
    }

    async fn exists_by_project_and_user(
        &self,
        project_id: &Uuid,
        user_id: &Uuid,
    ) -> Result<bool, DomainError> {
        self.write_repo
            .exists_by_project_and_user(project_id, user_id)
            .await
    }
}

impl MemberRepository for MemberRepositoryImpl {}

#[cfg(test)]
mod scoped_read_tests {
    use super::MemberReadRepositoryImpl;
    use crate::repository::project_member_role_permission_repository::ProjectMemberRolePermissionReadRepositoryImpl;
    use crate::repository::role_permission_repository::RolePermissionReadRepositoryImpl;
    use manifesto_domain::port::MemberReadRepository;
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn find_by_project_and_active_member_scope_reads(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let project_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let member_id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        let member_row = super::project_members::Model {
            id: member_id,
            project_id,
            user_id,
            source: "direct".into(),
            added_by: None,
            added_at: now,
            removed_at: None,
            removal_reason: None,
            grace_period_ends_at: None,
            last_access_at: None,
            is_owner: true,
        };
        let scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(project_id.to_string()),
        )])];
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([scope.clone()])
                .append_query_results([vec![member_row.clone()]])
                .append_query_results([Vec::<
                    crate::repository::entity::project_member_role_permissions::Model,
                >::new()])
                .append_query_results([scope.clone()])
                .append_query_results([vec![member_row]])
                .append_query_results([Vec::<
                    crate::repository::entity::project_member_role_permissions::Model,
                >::new()])
                .append_query_results([scope.clone()])
                .append_query_errors([DbErr::Custom("list fail".into())])
                .append_query_results([scope])
                .append_query_errors([DbErr::Custom("active fail".into())])
                .into_connection(),
        );
        let rp = Arc::new(RolePermissionReadRepositoryImpl::new(db.clone()));
        let pmrp = Arc::new(ProjectMemberRolePermissionReadRepositoryImpl::new(
            db.clone(),
            rp,
        ));
        let repo = MemberReadRepositoryImpl::new(db, pmrp);
        assert!(matches!(
            repo.find_by_project(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(repo.find_by_project(&project_id).await?.len(), 1);
        assert!(repo
            .find_active_by_project_and_user(&Uuid::nil(), &user_id)
            .await?
            .is_none());
        assert_eq!(
            repo.find_active_by_project_and_user(&project_id, &user_id)
                .await?
                .map(|m| m.id),
            Some(member_id)
        );
        assert!(repo.find_by_project(&project_id).await.is_err());
        assert!(repo
            .find_active_by_project_and_user(&project_id, &user_id)
            .await
            .is_err());
        Ok(())
    }

    fn sample_member(
        project_id: Uuid,
        user_id: Uuid,
        member_id: Uuid,
    ) -> super::project_members::Model {
        let now = chrono::Utc::now().fixed_offset();
        super::project_members::Model {
            id: member_id,
            project_id,
            user_id,
            source: "direct".into(),
            added_by: None,
            added_at: now,
            removed_at: None,
            removal_reason: None,
            grace_period_ends_at: None,
            last_access_at: None,
            is_owner: true,
        }
    }

    #[tokio::test]
    async fn member_read_repo_scopes_restorable_owner_list_and_count(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use manifesto_domain::value_objects::MemberSource;

        let (project_id, user_id, member_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let row = sample_member(project_id, user_id, member_id);
        let scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(project_id.to_string()),
        )])];
        let empty_pmrp =
            Vec::<crate::repository::entity::project_member_role_permissions::Model>::new();
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([scope.clone()])
                .append_query_results([Vec::<super::project_members::Model>::new()])
                .append_query_results([scope.clone()])
                .append_query_results([vec![row.clone()]])
                .append_query_results([empty_pmrp.clone()])
                .append_query_results([scope.clone()])
                .append_query_results([vec![row.clone()]])
                .append_query_results([empty_pmrp.clone()])
                .append_query_results([scope.clone()])
                .append_query_results([vec![row.clone()]])
                .append_query_results([empty_pmrp.clone()])
                .append_query_results([scope.clone()])
                .append_query_results([vec![row]])
                .append_query_results([empty_pmrp])
                .append_query_results([scope])
                .append_query_results([cnt])
                .into_connection(),
        );
        let rp = Arc::new(RolePermissionReadRepositoryImpl::new(db.clone()));
        let pmrp = Arc::new(ProjectMemberRolePermissionReadRepositoryImpl::new(
            db.clone(),
            rp,
        ));
        let r = MemberReadRepositoryImpl::new(db, pmrp);
        assert!(r
            .find_by_project_and_user(&Uuid::nil(), &user_id)
            .await?
            .is_none());
        assert_eq!(
            r.find_by_project_and_user(&project_id, &user_id)
                .await?
                .map(|m| m.id),
            Some(member_id)
        );
        assert!(r
            .find_restorable_by_project_and_user(&Uuid::nil(), &user_id)
            .await?
            .is_none());
        assert_eq!(
            r.find_restorable_by_project_and_user(&project_id, &user_id)
                .await?
                .map(|m| m.id),
            Some(member_id)
        );
        assert!(r.find_active_owner(&Uuid::nil()).await?.is_none());
        assert_eq!(
            r.find_active_owner(&project_id).await?.map(|m| m.id),
            Some(member_id)
        );
        assert!(matches!(
            r.list_with_filters(&Uuid::nil(), None, true, 0, 10)
                .await?
                .as_slice(),
            []
        ));
        assert_eq!(
            r.list_with_filters(&project_id, Some(MemberSource::Direct), true, 0, 10)
                .await?
                .len(),
            1
        );
        assert_eq!(r.count_active(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_active(&project_id).await?, 1);
        Ok(())
    }

    #[tokio::test]
    async fn member_write_repo_scopes_save_and_exists() -> Result<(), Box<dyn std::error::Error>> {
        use super::{MemberMapper, MemberWriteRepositoryImpl};
        use manifesto_domain::port::MemberWriteRepository;

        let (project_id, user_id, member_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let row = sample_member(project_id, user_id, member_id);
        let domain = MemberMapper::to_domain(row.clone())?;
        let scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(project_id.to_string()),
        )])];
        let empty_pmrp =
            Vec::<crate::repository::entity::project_member_role_permissions::Model>::new();
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([scope.clone()])
                .append_query_results([Vec::<super::project_members::Model>::new()])
                .append_query_results([vec![row]])
                .append_query_results([empty_pmrp])
                .append_query_results([scope])
                .append_query_results([cnt])
                .into_connection(),
        );
        let rp = Arc::new(RolePermissionReadRepositoryImpl::new(db.clone()));
        let pmrp = Arc::new(ProjectMemberRolePermissionReadRepositoryImpl::new(
            db.clone(),
            rp,
        ));
        let w = MemberWriteRepositoryImpl::new(db, pmrp);
        assert_eq!(w.save(&domain).await?.id, member_id);
        assert!(!w.exists_by_project_and_user(&Uuid::nil(), &user_id).await?);
        assert!(w.exists_by_project_and_user(&project_id, &user_id).await?);
        Ok(())
    }
}
