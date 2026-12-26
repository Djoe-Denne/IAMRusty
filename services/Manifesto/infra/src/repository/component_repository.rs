use async_trait::async_trait;
use manifesto_domain::entity::ProjectComponent;
use manifesto_domain::port::{
    ComponentReadRepository, ComponentRepository, ComponentWriteRepository,
};
use manifesto_domain::value_objects::ComponentStatus;
use rustycog::core::error::DomainError;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter, TransactionTrait as _,
};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use super::entity::{prelude::ProjectComponents, project_components};

pub struct ComponentMapper;

impl ComponentMapper {
    /// Map a `SeaORM` component row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `model.status` is not a recognized component status.
    pub fn to_domain(model: project_components::Model) -> Result<ProjectComponent, DomainError> {
        Ok(ProjectComponent {
            id: model.id,
            project_id: model.project_id,
            component_type: model.component_type,
            status: ComponentStatus::from_str(&model.status)?,
            added_at: model.added_at.naive_utc().and_utc(),
            configured_at: model.configured_at.map(|dt| dt.naive_utc().and_utc()),
            activated_at: model.activated_at.map(|dt| dt.naive_utc().and_utc()),
            disabled_at: model.disabled_at.map(|dt| dt.naive_utc().and_utc()),
        })
    }

    #[must_use]
    pub fn to_active_model(component: &ProjectComponent) -> project_components::ActiveModel {
        project_components::ActiveModel {
            id: ActiveValue::Set(component.id),
            project_id: ActiveValue::Set(component.project_id),
            component_type: ActiveValue::Set(component.component_type.clone()),
            status: ActiveValue::Set(component.status.as_str().to_string()),
            added_at: ActiveValue::Set(component.added_at.into()),
            configured_at: ActiveValue::Set(component.configured_at.map(std::convert::Into::into)),
            activated_at: ActiveValue::Set(component.activated_at.map(std::convert::Into::into)),
            disabled_at: ActiveValue::Set(component.disabled_at.map(std::convert::Into::into)),
        }
    }
}

#[derive(Clone)]
pub struct ComponentReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ComponentReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    async fn find_by_id_scoped(&self, id: &Uuid) -> Result<Option<ProjectComponent>, DomainError> {
        if id.is_nil() {
            return Ok(None);
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        if tenant_vault::set_rls_setting(&txn, "app.current_component_id", &id.to_string())
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "Failed to install component RLS scope",
            ));
        }
        let component = ProjectComponents::find_by_id(*id)
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let component = super::project_repository::finish_rls_txn(txn, component).await?;

        match component {
            Some(model) => Ok(Some(ComponentMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn find_by_project_scoped(
        &self,
        project_id: &Uuid,
    ) -> Result<Vec<ProjectComponent>, DomainError> {
        if project_id.is_nil() {
            return Ok(Vec::new());
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let components = ProjectComponents::find()
            .filter(project_components::Column::ProjectId.eq(*project_id))
            .all(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let rows = super::project_repository::finish_rls_txn(txn, components).await?;

        rows.into_iter().map(ComponentMapper::to_domain).collect()
    }

    async fn find_by_project_and_type_scoped(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<Option<ProjectComponent>, DomainError> {
        if project_id.is_nil() {
            return Ok(None);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let component = ProjectComponents::find()
            .filter(project_components::Column::ProjectId.eq(*project_id))
            .filter(project_components::Column::ComponentType.eq(component_type))
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let component = super::project_repository::finish_rls_txn(txn, component).await?;

        match component {
            Some(model) => Ok(Some(ComponentMapper::to_domain(model)?)),
            None => Ok(None),
        }
    }

    async fn count_active_by_project_scoped(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        if project_id.is_nil() {
            return Ok(0);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let count = ProjectComponents::find()
            .filter(project_components::Column::ProjectId.eq(*project_id))
            .filter(project_components::Column::Status.eq("active"))
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::project_repository::finish_rls_txn(txn, count).await?;

        i64::try_from(count)
            .map_err(|_| DomainError::internal_error("active component count does not fit in i64"))
    }
}

#[async_trait]
impl ComponentReadRepository for ComponentReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ProjectComponent>, DomainError> {
        self.find_by_id_scoped(id).await
    }

    async fn find_by_project(
        &self,
        project_id: &Uuid,
    ) -> Result<Vec<ProjectComponent>, DomainError> {
        self.find_by_project_scoped(project_id).await
    }

    async fn find_by_project_and_type(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<Option<ProjectComponent>, DomainError> {
        self.find_by_project_and_type_scoped(project_id, component_type)
            .await
    }

    async fn count_active_by_project(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        self.count_active_by_project_scoped(project_id).await
    }
}

#[derive(Clone)]
pub struct ComponentWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ComponentWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Mappe une violation d'unicité DB (T3) vers un conflit 409.
    ///
    /// Sous course réelle, la contrainte `project_components_unique` tranche :
    /// l'écriture fautive devient `ResourceAlreadyExists` (409), pas une
    /// erreur interne (500). Le refus vient de la base, pas d'un `if` applicatif.
    fn map_unique_conflict(err: &sea_orm::DbErr, component_type: &str) -> DomainError {
        if crate::apparatus_mapping::is_unique_violation(err) {
            DomainError::resource_already_exists("Component", component_type)
        } else {
            DomainError::internal_error(&err.to_string())
        }
    }

    /// Persist a component using an existing connection.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query, insert, or update fails.
    /// A `UNIQUE` violation on `(project_id, component_type)` maps to
    /// `ResourceAlreadyExists` (HTTP 409).
    pub async fn save_with_connection<C>(
        db: &C,
        component: &ProjectComponent,
    ) -> Result<ProjectComponent, DomainError>
    where
        C: ConnectionTrait,
    {
        let exists = ProjectComponents::find_by_id(component.id)
            .one(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?
            .is_some();
        let active_model = ComponentMapper::to_active_model(component);
        let model = if exists {
            active_model
                .update(db)
                .await
                .map_err(|e| Self::map_unique_conflict(&e, &component.component_type))?
        } else {
            active_model
                .insert(db)
                .await
                .map_err(|e| Self::map_unique_conflict(&e, &component.component_type))?
        };
        ComponentMapper::to_domain(model)
    }

    /// Delete a component using an existing connection.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the delete fails or the row is missing.
    pub async fn delete_with_connection<C>(db: &C, id: &Uuid) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        let result = ProjectComponents::delete_by_id(*id)
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found(
                "ProjectComponent",
                &id.to_string(),
            ));
        }
        Ok(())
    }
    async fn save_scoped(
        &self,
        component: &ProjectComponent,
    ) -> Result<ProjectComponent, DomainError> {
        let txn = super::project_repository::begin_project_read_txn(
            self.db.as_ref(),
            component.project_id,
        )
        .await?;
        let saved = Self::save_with_connection(&txn, component).await;
        super::project_repository::finish_rls_txn(txn, saved).await
    }

    async fn delete_scoped(&self, id: &Uuid) -> Result<(), DomainError> {
        if id.is_nil() {
            return Err(DomainError::entity_not_found(
                "ProjectComponent",
                &id.to_string(),
            ));
        }
        let txn = self
            .db
            .begin()
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        let deleted = async {
            tenant_vault::set_rls_setting(&txn, "app.current_component_id", &id.to_string())
                .await
                .map_err(|_| {
                    DomainError::internal_error("Failed to install component RLS scope")
                })?;
            if let Some(model) = ProjectComponents::find_by_id(*id)
                .one(&txn)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
            {
                tenant_vault::set_project_scope(&txn, model.project_id)
                    .await
                    .map_err(|_| {
                        DomainError::internal_error("Failed to install project RLS scope")
                    })?;
            }
            Self::delete_with_connection(&txn, id).await
        }
        .await;
        super::project_repository::finish_rls_txn(txn, deleted).await
    }

    async fn exists_by_project_and_type_scoped(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<bool, DomainError> {
        if project_id.is_nil() {
            return Ok(false);
        }
        let txn = super::project_repository::begin_project_read_txn(self.db.as_ref(), *project_id)
            .await?;
        let count = ProjectComponents::find()
            .filter(project_components::Column::ProjectId.eq(*project_id))
            .filter(project_components::Column::ComponentType.eq(component_type))
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = super::project_repository::finish_rls_txn(txn, count).await?;

        Ok(count > 0)
    }
}

#[async_trait]
impl ComponentWriteRepository for ComponentWriteRepositoryImpl {
    async fn save(&self, component: &ProjectComponent) -> Result<ProjectComponent, DomainError> {
        self.save_scoped(component).await
    }

    async fn delete(&self, id: &Uuid) -> Result<(), DomainError> {
        self.delete_scoped(id).await
    }

    async fn exists_by_project_and_type(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<bool, DomainError> {
        self.exists_by_project_and_type_scoped(project_id, component_type)
            .await
    }
}

#[derive(Clone)]
pub struct ComponentRepositoryImpl {
    read_repo: Arc<dyn ComponentReadRepository>,
    write_repo: Arc<dyn ComponentWriteRepository>,
}

impl ComponentRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn ComponentReadRepository>,
        write_repo: Arc<dyn ComponentWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl ComponentReadRepository for ComponentRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<ProjectComponent>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_project(
        &self,
        project_id: &Uuid,
    ) -> Result<Vec<ProjectComponent>, DomainError> {
        self.read_repo.find_by_project(project_id).await
    }

    async fn find_by_project_and_type(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<Option<ProjectComponent>, DomainError> {
        self.read_repo
            .find_by_project_and_type(project_id, component_type)
            .await
    }

    async fn count_active_by_project(&self, project_id: &Uuid) -> Result<i64, DomainError> {
        self.read_repo.count_active_by_project(project_id).await
    }
}

#[async_trait]
impl ComponentWriteRepository for ComponentRepositoryImpl {
    async fn save(&self, component: &ProjectComponent) -> Result<ProjectComponent, DomainError> {
        self.write_repo.save(component).await
    }

    async fn delete(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete(id).await
    }

    async fn exists_by_project_and_type(
        &self,
        project_id: &Uuid,
        component_type: &str,
    ) -> Result<bool, DomainError> {
        self.write_repo
            .exists_by_project_and_type(project_id, component_type)
            .await
    }
}

impl ComponentRepository for ComponentRepositoryImpl {}

#[cfg(test)]
mod scoped_read_tests {
    use super::ComponentReadRepositoryImpl;
    use manifesto_domain::port::ComponentReadRepository;
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn find_by_project_scopes_read_and_short_circuits_nil(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let project_id = Uuid::new_v4();
        let comp_id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        let comp_row = super::project_components::Model {
            id: comp_id,
            project_id,
            component_type: "taskboard".into(),
            status: "active".into(),
            added_at: now,
            configured_at: None,
            activated_at: Some(now),
            disabled_at: None,
        };
        let scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(project_id.to_string()),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([scope.clone()])
            .append_query_results([vec![comp_row]])
            .append_query_results([scope])
            .append_query_errors([DbErr::Custom("query fail".into())])
            .into_connection();
        let repo = ComponentReadRepositoryImpl::new(Arc::new(db));
        assert!(matches!(
            repo.find_by_project(&Uuid::nil()).await?.as_slice(),
            []
        ));
        assert_eq!(repo.find_by_project(&project_id).await?.len(), 1);
        assert!(repo.find_by_project(&project_id).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn component_read_and_write_repos_scope_all_rls_paths(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::{ComponentMapper, ComponentWriteRepositoryImpl};
        use manifesto_domain::port::ComponentWriteRepository;
        use sea_orm::MockExecResult;

        let project_id = Uuid::new_v4();
        let comp_id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        let comp_row = super::project_components::Model {
            id: comp_id,
            project_id,
            component_type: "taskboard".into(),
            status: "active".into(),
            added_at: now,
            configured_at: None,
            activated_at: Some(now),
            disabled_at: None,
        };
        let domain = ComponentMapper::to_domain(comp_row.clone())?;
        let proj_scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(project_id.to_string()),
        )])];
        let comp_scope = vec![BTreeMap::from([(
            "rls_scope".to_owned(),
            sea_orm::Value::from(comp_id.to_string()),
        )])];
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([comp_scope.clone()])
                .append_query_results([vec![comp_row.clone()]])
                .append_query_results([proj_scope.clone()])
                .append_query_results([vec![comp_row.clone()]])
                .append_query_results([proj_scope.clone()])
                .append_query_results([cnt.clone()])
                .append_query_results([proj_scope.clone()])
                .append_query_results([Vec::<super::project_components::Model>::new()])
                .append_query_results([vec![comp_row.clone()]])
                .append_query_results([comp_scope])
                .append_query_results([vec![comp_row]])
                .append_query_results([proj_scope.clone()])
                .append_exec_results([MockExecResult {
                    last_insert_id: 0,
                    rows_affected: 1,
                }])
                .append_query_results([proj_scope])
                .append_query_results([cnt])
                .into_connection(),
        );
        let r = ComponentReadRepositoryImpl::new(db.clone());
        let w = ComponentWriteRepositoryImpl::new(db);
        assert!(r.find_by_id(&Uuid::nil()).await?.is_none());
        assert_eq!(r.find_by_id(&comp_id).await?.map(|c| c.id), Some(comp_id));
        assert!(r
            .find_by_project_and_type(&Uuid::nil(), "taskboard")
            .await?
            .is_none());
        assert_eq!(
            r.find_by_project_and_type(&project_id, "taskboard")
                .await?
                .map(|c| c.id),
            Some(comp_id)
        );
        assert_eq!(r.count_active_by_project(&Uuid::nil()).await?, 0);
        assert_eq!(r.count_active_by_project(&project_id).await?, 1);
        assert_eq!(w.save(&domain).await?.id, comp_id);
        assert!(w.delete(&Uuid::nil()).await.is_err());
        w.delete(&comp_id).await?;
        assert!(
            !w.exists_by_project_and_type(&Uuid::nil(), "taskboard")
                .await?
        );
        assert!(
            w.exists_by_project_and_type(&project_id, "taskboard")
                .await?
        );
        Ok(())
    }
}
