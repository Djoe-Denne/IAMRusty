use async_trait::async_trait;
use manifesto_domain::entity::Project;
use manifesto_domain::port::{
    ProjectListFilters, ProjectReadRepository, ProjectRepository, ProjectWriteRepository,
    OWNER_BATCH,
};
use manifesto_domain::value_objects::{DataClassification, OwnerType, ProjectStatus, Visibility};
use rustycog::core::error::DomainError;
use sea_orm::{
    sea_query::{Expr, LikeExpr},
    ActiveModelTrait, ActiveValue, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DbBackend, EntityTrait, Order, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait, Statement, TransactionTrait,
};
use std::str::FromStr;
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{prelude::Projects, project_members, projects};

pub struct ProjectMapper;

impl ProjectMapper {
    /// Map a `SeaORM` project row to the domain entity.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if a persisted enum field is not a recognized value.
    pub fn to_domain(model: projects::Model) -> Result<Project, DomainError> {
        let owner_type = OwnerType::from_str(&model.owner_type)?;
        let protected = match (owner_type, model.content_id, model.content_revision) {
            (OwnerType::Personal, None, None) => None,
            (OwnerType::Organization, Some(record), Some(revision))
                if !record.is_nil()
                    && (0..=model.revision).contains(&revision)
                    && model.name == manifesto_domain::entity::project::PROTECTED_LABEL
                    && model.description.is_none()
                    && model.visibility != "public" =>
            {
                Some(manifesto_domain::entity::project::ProtectedContent { record, revision })
            }
            _ => {
                return Err(DomainError::internal_error(
                    "Inconsistent project protection",
                ))
            }
        };
        Ok(Project {
            id: model.id,
            name: model.name,
            description: model.description,
            status: ProjectStatus::from_str(&model.status)?,
            protected,
            owner_type,
            owner_id: model.owner_id,
            created_by: model.created_by,
            visibility: Visibility::from_str(&model.visibility)?,
            external_collaboration_enabled: model.external_collaboration_enabled,
            data_classification: DataClassification::from_str(&model.data_classification)?,
            revision: model.revision,
            archive_reason: model.archive_reason,
            archived_at: model.archived_at.map(|dt| dt.naive_utc().and_utc()),
            archived_by_user_id: model.archived_by_user_id,
            archived_by_issuer: model.archived_by_issuer,
            created_by_erased: model.created_by_erased,
            owner_erased: model.owner_erased,
            created_at: model.created_at.naive_utc().and_utc(),
            updated_at: model.updated_at.naive_utc().and_utc(),
            published_at: model.published_at.map(|dt| dt.naive_utc().and_utc()),
        })
    }

    #[must_use]
    pub fn to_active_model(project: &Project) -> projects::ActiveModel {
        projects::ActiveModel {
            id: ActiveValue::Set(project.id),
            name: ActiveValue::Set(project.name.clone()),
            description: ActiveValue::Set(project.description.clone()),
            content_id: ActiveValue::Set(project.protected.map(|p| p.record)),
            content_revision: ActiveValue::Set(project.protected.map(|p| p.revision)),
            status: ActiveValue::Set(project.status.as_str().to_string()),
            owner_type: ActiveValue::Set(project.owner_type.as_str().to_string()),
            owner_id: ActiveValue::Set(project.owner_id),
            created_by: ActiveValue::Set(project.created_by),
            visibility: ActiveValue::Set(project.visibility.as_str().to_string()),
            external_collaboration_enabled: ActiveValue::Set(
                project.external_collaboration_enabled,
            ),
            data_classification: ActiveValue::Set(project.data_classification.as_str().to_string()),
            revision: ActiveValue::Set(project.revision),
            archive_reason: ActiveValue::Set(project.archive_reason.clone()),
            archived_at: ActiveValue::Set(project.archived_at.map(std::convert::Into::into)),
            archived_by_user_id: ActiveValue::Set(project.archived_by_user_id),
            archived_by_issuer: ActiveValue::Set(project.archived_by_issuer.clone()),
            created_by_erased: ActiveValue::Set(project.created_by_erased),
            owner_erased: ActiveValue::Set(project.owner_erased),
            created_at: ActiveValue::Set(project.created_at.into()),
            updated_at: ActiveValue::Set(project.updated_at.into()),
            published_at: ActiveValue::Set(project.published_at.map(std::convert::Into::into)),
        }
    }
}

#[derive(Clone)]
pub struct ProjectReadRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ProjectReadRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    async fn find_by_id_scoped(&self, id: &Uuid) -> Result<Option<Project>, DomainError> {
        debug!("Finding project by ID: {}", id);
        if id.is_nil() {
            return Ok(None);
        }
        let txn = begin_project_read_txn(self.db.as_ref(), *id).await?;
        let project = Projects::find_by_id(*id)
            .one(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        finish_rls_txn(txn, project)
            .await?
            .map(ProjectMapper::to_domain)
            .transpose()
    }

    async fn find_by_owner_scoped(
        &self,
        owner_type: OwnerType,
        owner_id: &Uuid,
    ) -> Result<Vec<Project>, DomainError> {
        debug!("Finding projects by owner: {} {}", owner_type, owner_id);
        if owner_id.is_nil() {
            return Ok(Vec::new());
        }
        let txn = begin_owner_read_txn(self.db.as_ref(), owner_type, *owner_id).await?;
        let projects = Projects::find()
            .filter(projects::Column::OwnerType.eq(owner_type.as_str()))
            .filter(projects::Column::OwnerId.eq(*owner_id))
            .order_by(projects::Column::CreatedAt, Order::Desc)
            .all(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        finish_rls_txn(txn, projects)
            .await?
            .into_iter()
            .map(ProjectMapper::to_domain)
            .collect()
    }

    async fn organization_owners_scoped(
        &self,
        _filters: &ProjectListFilters,
        after: Option<Uuid>,
    ) -> Result<Vec<Uuid>, DomainError> {
        let limit = i32::try_from(OWNER_BATCH)
            .map_err(|_| DomainError::internal_error("invalid owner batch size"))?;
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT owner_id FROM public.list_organization_project_owners($1, $2)",
                [after.into(), limit.into()],
            ))
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        rows.into_iter()
            .map(|row| {
                row.try_get::<Uuid>("", "owner_id")
                    .map_err(|e| DomainError::internal_error(&e.to_string()))
            })
            .collect()
    }

    async fn list_with_filters_scoped(
        &self,
        filters: ProjectListFilters,
    ) -> Result<Vec<Project>, DomainError> {
        debug!("Listing projects with filters");
        let query = visible_projects(&filters)?;
        let txn = begin_list_read_txn(self.db.as_ref(), &filters).await?;
        let projects = query
            .order_by(projects::Column::CreatedAt, Order::Desc)
            .order_by(projects::Column::Id, Order::Asc)
            .paginate(&txn, u64::from(filters.page_size))
            .fetch_page(u64::from(filters.page))
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        finish_rls_txn(txn, projects)
            .await?
            .into_iter()
            .map(ProjectMapper::to_domain)
            .collect()
    }

    async fn count_with_filters_scoped(
        &self,
        filters: ProjectListFilters,
    ) -> Result<i64, DomainError> {
        debug!("Counting projects with filters");
        let query = visible_projects(&filters)?;
        let txn = begin_list_read_txn(self.db.as_ref(), &filters).await?;
        let count = query
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = finish_rls_txn(txn, count).await?;

        i64::try_from(count)
            .map_err(|_| DomainError::internal_error("project count does not fit in i64"))
    }
}

fn public_live_condition() -> Condition {
    Condition::all()
        .add(projects::Column::Visibility.eq(Visibility::Public.as_str()))
        .add(projects::Column::Status.eq(ProjectStatus::Active.as_str()))
}

fn independent_access(filters: &ProjectListFilters) -> Condition {
    filters
        .viewer_user_id
        .map_or_else(public_live_condition, |user_id| {
            let membership = project_members::Entity::find()
                .select_only()
                .column(project_members::Column::ProjectId)
                .filter(project_members::Column::UserId.eq(user_id))
                .filter(project_members::Column::RemovedAt.is_null())
                .filter(
                    Condition::any()
                        .add(projects::Column::Status.ne(ProjectStatus::Suspended.as_str()))
                        .add(project_members::Column::IsOwner.eq(true))
                        .add(Expr::cust(
                            r"EXISTS (
                                    SELECT 1
                                    FROM project_member_role_permissions pmr
                                    JOIN role_permissions rp ON rp.id = pmr.role_permission_id
                                    WHERE pmr.member_id = project_members.id
                                      AND rp.resource_id = 'project'
                                      AND rp.permission_id IN ('admin', 'owner')
                                )",
                        )),
                )
                .into_query();
            let mut access = Condition::any()
                .add(public_live_condition())
                .add(projects::Column::Id.in_subquery(membership));
            if !filters.org_viewer_ids.is_empty() {
                access =
                    access.add(
                        Condition::all()
                            .add(projects::Column::OwnerType.eq(OwnerType::Organization.as_str()))
                            .add(projects::Column::OwnerId.is_in(filters.org_viewer_ids.clone()))
                            .add(projects::Column::Visibility.is_in([
                                Visibility::Internal.as_str(),
                                Visibility::Public.as_str(),
                            ]))
                            .add(projects::Column::Status.is_in([
                                ProjectStatus::Draft.as_str(),
                                ProjectStatus::Active.as_str(),
                            ])),
                    );
            }
            if !filters.org_admin_ids.is_empty() {
                access = access.add(
                    Condition::all()
                        .add(projects::Column::OwnerType.eq(OwnerType::Organization.as_str()))
                        .add(projects::Column::OwnerId.is_in(filters.org_admin_ids.clone())),
                );
            }
            access
        })
}

fn escape_like_pattern(term: &str) -> String {
    let mut escaped = String::with_capacity(term.len().saturating_add(2));
    escaped.push('%');
    for ch in term.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('%');
    escaped
}

fn project_conditions(filters: &ProjectListFilters) -> Condition {
    let mut conditions = Condition::all();
    if let Some(ot) = filters.owner_type {
        conditions = conditions.add(projects::Column::OwnerType.eq(ot.as_str()));
    }
    if let Some(oid) = filters.owner_id {
        conditions = conditions.add(projects::Column::OwnerId.eq(oid));
    }
    if let Some(s) = filters.status {
        conditions = conditions.add(projects::Column::Status.eq(s.as_str()));
    }
    if let Some(term) = &filters.search {
        conditions = conditions.add(
            projects::Column::Name.like(LikeExpr::new(escape_like_pattern(term)).escape('\\')),
        );
    }
    conditions
}

fn visible_projects(
    filters: &ProjectListFilters,
) -> Result<sea_orm::Select<Projects>, DomainError> {
    let query = Projects::find().filter(project_conditions(filters));
    let independent = independent_access(filters);
    let Some(scope) = &filters.directory else {
        return Ok(query.filter(independent));
    };
    if filters.viewer_user_id.is_none() {
        return Err(DomainError::invalid_input("Missing directory principal"));
    }
    // Bind one JSON object per predicate instead of interpolating an OR for
    // each rule. Its keys are admitted owners, its values their exact grants.
    let admitted = serde_json::to_string(&scope.keys().collect::<Vec<_>>())
        .map_err(|_| DomainError::internal_error("Invalid directory owners"))?;
    let mapped = serde_json::to_string(scope.as_ref())
        .map_err(|_| DomainError::internal_error("Invalid directory scope"))?;
    let eligible = Condition::any()
        .add(projects::Column::OwnerType.eq(OwnerType::Personal.as_str()))
        .add(Expr::cust_with_values(
            "jsonb_exists($1::jsonb, projects.owner_id::text)",
            [admitted],
        ));
    let rule = Condition::all()
        .add(projects::Column::OwnerType.eq(OwnerType::Organization.as_str()))
        .add(projects::Column::Status.ne(ProjectStatus::Suspended.as_str()))
        .add(Expr::cust_with_values(
            "jsonb_exists(($1::jsonb -> projects.owner_id::text), projects.id::text)",
            [mapped],
        ));
    Ok(query
        .filter(eligible)
        .filter(Condition::any().add(independent).add(rule)))
}

pub(crate) async fn begin_project_read_txn(
    db: &DatabaseConnection,
    project_id: Uuid,
) -> Result<sea_orm::DatabaseTransaction, DomainError> {
    let txn = db
        .begin()
        .await
        .map_err(|e| DomainError::internal_error(&e.to_string()))?;
    if tenant_vault::set_project_scope(&txn, project_id)
        .await
        .is_err()
    {
        let _ = txn.rollback().await;
        return Err(DomainError::internal_error(
            "Failed to install project RLS scope",
        ));
    }
    Ok(txn)
}

pub(crate) async fn finish_rls_txn<T>(
    txn: sea_orm::DatabaseTransaction,
    outcome: Result<T, DomainError>,
) -> Result<T, DomainError> {
    match outcome {
        Ok(value) => {
            txn.commit()
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;
            Ok(value)
        }
        Err(err) => {
            let _ = txn.rollback().await;
            Err(err)
        }
    }
}

async fn begin_owner_read_txn(
    db: &DatabaseConnection,
    owner_type: OwnerType,
    owner_id: Uuid,
) -> Result<sea_orm::DatabaseTransaction, DomainError> {
    let setting = match owner_type {
        OwnerType::Organization => "app.current_org_id",
        OwnerType::Personal => "app.current_user_id",
    };
    let txn = db
        .begin()
        .await
        .map_err(|e| DomainError::internal_error(&e.to_string()))?;
    let owner = owner_id.to_string();
    let installed = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config($1, $2, true) AS owner_scope",
            [setting.into(), owner.as_str().into()],
        ))
        .await
        .ok()
        .flatten()
        .and_then(|row| row.try_get::<String>("", "owner_scope").ok());
    if installed.as_deref() != Some(owner.as_str()) {
        let _ = txn.rollback().await;
        return Err(DomainError::internal_error(
            "Failed to install owner RLS scope",
        ));
    }
    Ok(txn)
}

async fn begin_list_read_txn(
    db: &DatabaseConnection,
    filters: &ProjectListFilters,
) -> Result<sea_orm::DatabaseTransaction, DomainError> {
    let txn = db
        .begin()
        .await
        .map_err(|e| DomainError::internal_error(&e.to_string()))?;
    let mut project_ids = Vec::new();
    if let Some(user_id) = filters.viewer_user_id.filter(|id| !id.is_nil()) {
        if tenant_vault::set_rls_setting(&txn, "app.current_user_id", &user_id.to_string())
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "Failed to install viewer RLS scope",
            ));
        }
        let rows = project_members::Entity::find()
            .select_only()
            .column(project_members::Column::ProjectId)
            .filter(project_members::Column::UserId.eq(user_id))
            .filter(project_members::Column::RemovedAt.is_null())
            .into_tuple::<Uuid>()
            .all(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        match rows {
            Ok(ids) => project_ids.extend(ids),
            Err(err) => {
                let _ = txn.rollback().await;
                return Err(err);
            }
        }
    }
    let mut org_ids: Vec<Uuid> = filters
        .org_viewer_ids
        .iter()
        .chain(filters.org_admin_ids.iter())
        .copied()
        .collect();
    if filters.owner_type == Some(OwnerType::Organization) {
        if let Some(owner_id) = filters.owner_id.filter(|id| !id.is_nil()) {
            org_ids.push(owner_id);
        }
    }
    if let Some(directory) = &filters.directory {
        org_ids.extend(directory.keys().copied());
        for ids in directory.values() {
            project_ids.extend(ids.iter().copied());
        }
    }
    if !org_ids.is_empty() {
        let formatted = tenant_vault::format_uuid_array(&org_ids);
        if tenant_vault::set_rls_setting(&txn, "app.current_org_ids", &formatted)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "Failed to install org-list RLS scope",
            ));
        }
    }
    if !project_ids.is_empty() {
        let formatted = tenant_vault::format_uuid_array(&project_ids);
        if tenant_vault::set_rls_setting(&txn, "app.current_project_ids", &formatted)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "Failed to install project-list RLS scope",
            ));
        }
    }
    Ok(txn)
}

#[async_trait]
impl ProjectReadRepository for ProjectReadRepositoryImpl {
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Project>, DomainError> {
        self.find_by_id_scoped(id).await
    }

    async fn find_by_owner(
        &self,
        owner_type: OwnerType,
        owner_id: &Uuid,
    ) -> Result<Vec<Project>, DomainError> {
        self.find_by_owner_scoped(owner_type, owner_id).await
    }

    async fn organization_owners(
        &self,
        filters: &ProjectListFilters,
        after: Option<Uuid>,
    ) -> Result<Vec<Uuid>, DomainError> {
        self.organization_owners_scoped(filters, after).await
    }

    async fn list_with_filters(
        &self,
        filters: ProjectListFilters,
    ) -> Result<Vec<Project>, DomainError> {
        self.list_with_filters_scoped(filters).await
    }

    async fn count(&self) -> Result<i64, DomainError> {
        debug!("Counting total projects");

        let count = Projects::find()
            .count(self.db.as_ref())
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;

        i64::try_from(count)
            .map_err(|_| DomainError::internal_error("project count does not fit in i64"))
    }

    async fn count_with_filters(&self, filters: ProjectListFilters) -> Result<i64, DomainError> {
        self.count_with_filters_scoped(filters).await
    }
}

#[derive(Clone)]
pub struct ProjectWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl ProjectWriteRepositoryImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Persist a project using an existing connection.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the query, insert, or update fails, or if mapping the row fails.
    pub async fn save_with_connection<C>(db: &C, project: &Project) -> Result<Project, DomainError>
    where
        C: ConnectionTrait,
    {
        let existing = Projects::find_by_id(project.id)
            .one(db)
            .await
            .map_err(|_| DomainError::internal_error("Project writer unavailable"))?;
        Self::persist(db, project, existing.as_ref()).await
    }

    /// Creation never promotes a concurrent insert into an update.
    pub(crate) async fn insert_with_connection<C>(
        db: &C,
        project: &Project,
    ) -> Result<Project, DomainError>
    where
        C: ConnectionTrait,
    {
        Self::persist(db, project, None).await
    }

    async fn persist<C>(
        db: &C,
        project: &Project,
        existing: Option<&projects::Model>,
    ) -> Result<Project, DomainError>
    where
        C: ConnectionTrait,
    {
        if project.owner_type == OwnerType::Organization
            && (project.protected.is_none()
                || project.name != manifesto_domain::entity::project::PROTECTED_LABEL
                || project.description.is_some()
                || project.visibility == Visibility::Public)
            || project.owner_type == OwnerType::Personal && project.protected.is_some()
            || existing.is_some_and(|row| {
                row.owner_type != project.owner_type.as_str()
                    || project.owner_type == OwnerType::Organization
                        && row.owner_id != project.owner_id
            })
        {
            return Err(DomainError::invalid_input(
                "Invalid project protection boundary",
            ));
        }

        let active_model = ProjectMapper::to_active_model(project);
        if existing.is_some() {
            let result = active_model
                .update(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            ProjectMapper::to_domain(result)
        } else {
            let inserted = active_model
                .insert(db)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?;

            ProjectMapper::to_domain(inserted)
        }
    }

    /// Delete a project using an existing connection.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the delete fails or the row is missing.
    pub async fn delete_by_id_with_connection<C>(db: &C, id: &Uuid) -> Result<(), DomainError>
    where
        C: ConnectionTrait,
    {
        let result = Projects::delete_by_id(*id)
            .exec(db)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()))?;
        if result.rows_affected == 0 {
            return Err(DomainError::entity_not_found("Project", &id.to_string()));
        }
        Ok(())
    }
    async fn save_scoped(&self, project: &Project) -> Result<Project, DomainError> {
        debug!("Saving project with ID: {}", project.id);
        let txn =
            begin_owner_read_txn(self.db.as_ref(), project.owner_type, project.owner_id).await?;
        if tenant_vault::set_project_scope(&txn, project.id)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "Failed to install project RLS scope",
            ));
        }
        let saved = Self::save_with_connection(&txn, project).await;
        finish_rls_txn(txn, saved).await
    }

    async fn delete_by_id_scoped(&self, id: &Uuid) -> Result<(), DomainError> {
        debug!("Deleting project by ID: {}", id);
        if id.is_nil() {
            return Err(DomainError::entity_not_found("Project", &id.to_string()));
        }
        let txn = begin_project_read_txn(self.db.as_ref(), *id).await?;
        let deleted = async {
            if let Some(model) = Projects::find_by_id(*id)
                .one(&txn)
                .await
                .map_err(|e| DomainError::internal_error(&e.to_string()))?
            {
                let key = if model.owner_type == OwnerType::Organization.as_str() {
                    "app.current_org_id"
                } else {
                    "app.current_user_id"
                };
                tenant_vault::set_rls_setting(&txn, key, &model.owner_id.to_string())
                    .await
                    .map_err(|_| {
                        DomainError::internal_error("Failed to install owner RLS scope")
                    })?;
            }
            Self::delete_by_id_with_connection(&txn, id).await
        }
        .await;
        finish_rls_txn(txn, deleted).await
    }

    async fn exists_by_id_scoped(&self, id: &Uuid) -> Result<bool, DomainError> {
        debug!("Checking if project exists by ID: {}", id);
        if id.is_nil() {
            return Ok(false);
        }
        let txn = begin_project_read_txn(self.db.as_ref(), *id).await?;
        let count = Projects::find_by_id(*id)
            .count(&txn)
            .await
            .map_err(|e| DomainError::internal_error(&e.to_string()));
        let count = finish_rls_txn(txn, count).await?;

        Ok(count > 0)
    }
}

#[async_trait]
impl ProjectWriteRepository for ProjectWriteRepositoryImpl {
    async fn save(&self, project: &Project) -> Result<Project, DomainError> {
        self.save_scoped(project).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.delete_by_id_scoped(id).await
    }

    async fn exists_by_id(&self, id: &Uuid) -> Result<bool, DomainError> {
        self.exists_by_id_scoped(id).await
    }
}

#[derive(Clone)]
pub struct ProjectRepositoryImpl {
    read_repo: Arc<dyn ProjectReadRepository>,
    write_repo: Arc<dyn ProjectWriteRepository>,
}

impl ProjectRepositoryImpl {
    pub fn new(
        read_repo: Arc<dyn ProjectReadRepository>,
        write_repo: Arc<dyn ProjectWriteRepository>,
    ) -> Self {
        Self {
            read_repo,
            write_repo,
        }
    }
}

#[async_trait]
impl ProjectReadRepository for ProjectRepositoryImpl {
    async fn organization_owners(
        &self,
        filters: &ProjectListFilters,
        after: Option<Uuid>,
    ) -> Result<Vec<Uuid>, DomainError> {
        self.read_repo.organization_owners(filters, after).await
    }

    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Project>, DomainError> {
        self.read_repo.find_by_id(id).await
    }

    async fn find_by_owner(
        &self,
        owner_type: OwnerType,
        owner_id: &Uuid,
    ) -> Result<Vec<Project>, DomainError> {
        self.read_repo.find_by_owner(owner_type, owner_id).await
    }

    async fn list_with_filters(
        &self,
        filters: ProjectListFilters,
    ) -> Result<Vec<Project>, DomainError> {
        self.read_repo.list_with_filters(filters).await
    }

    async fn count(&self) -> Result<i64, DomainError> {
        self.read_repo.count().await
    }

    async fn count_with_filters(&self, filters: ProjectListFilters) -> Result<i64, DomainError> {
        self.read_repo.count_with_filters(filters).await
    }
}

#[async_trait]
impl ProjectWriteRepository for ProjectRepositoryImpl {
    async fn save(&self, project: &Project) -> Result<Project, DomainError> {
        self.write_repo.save(project).await
    }

    async fn delete_by_id(&self, id: &Uuid) -> Result<(), DomainError> {
        self.write_repo.delete_by_id(id).await
    }

    async fn exists_by_id(&self, id: &Uuid) -> Result<bool, DomainError> {
        self.write_repo.exists_by_id(id).await
    }
}

impl ProjectRepository for ProjectRepositoryImpl {}

#[cfg(test)]
mod scoped_read_tests {
    use super::ProjectReadRepositoryImpl;
    use crate::repository::entity::projects;
    use chrono::Utc;
    use manifesto_domain::port::ProjectReadRepository;
    use manifesto_domain::value_objects::OwnerType;
    use sea_orm::{DbBackend, DbErr, MockDatabase};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    fn sample_row(proj_id: Uuid, owner_id: Uuid) -> projects::Model {
        let now = Utc::now().fixed_offset();
        projects::Model {
            id: proj_id,
            name: "Demo".into(),
            description: None,
            content_id: None,
            content_revision: None,
            status: "active".into(),
            owner_type: "personal".into(),
            owner_id,
            created_by: owner_id,
            visibility: "private".into(),
            external_collaboration_enabled: false,
            data_classification: "internal".into(),
            revision: 0,
            archive_reason: None,
            archived_at: None,
            archived_by_user_id: None,
            archived_by_issuer: None,
            created_by_erased: false,
            owner_erased: false,
            created_at: now,
            updated_at: now,
            published_at: None,
        }
    }

    #[tokio::test]
    async fn find_by_id_and_owner_scope_read_transactions() -> Result<(), Box<dyn std::error::Error>>
    {
        let proj_id = Uuid::new_v4();
        let owner_id = Uuid::new_v4();
        let row = sample_row(proj_id, owner_id);
        let proj_scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(proj_id.to_string()),
        )])];
        let owner_scope = vec![BTreeMap::from([(
            "owner_scope".to_owned(),
            sea_orm::Value::from(owner_id.to_string()),
        )])];
        let by_id_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([proj_scope.clone()])
            .append_query_results([vec![row.clone()]])
            .append_query_results([proj_scope])
            .append_query_errors([DbErr::Custom("by_id fail".into())])
            .append_query_errors([DbErr::Custom("scope fail".into())])
            .into_connection();
        let repo = ProjectReadRepositoryImpl::new(Arc::new(by_id_db));
        assert!(repo.find_by_id(&Uuid::nil()).await?.is_none());
        assert_eq!(
            repo.find_by_id(&proj_id).await?.map(|p| p.id),
            Some(proj_id)
        );
        assert!(repo.find_by_id(&proj_id).await.is_err());
        assert!(repo.find_by_id(&proj_id).await.is_err());

        let by_owner_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([owner_scope.clone()])
            .append_query_results([vec![row]])
            .append_query_results([owner_scope.clone()])
            .append_query_results([Vec::<projects::Model>::new()])
            .append_query_results([owner_scope])
            .append_query_errors([DbErr::Custom("owner fail".into())])
            .append_query_results([vec![BTreeMap::from([(
                "owner_scope".to_owned(),
                sea_orm::Value::from(Uuid::new_v4().to_string()),
            )])]])
            .into_connection();
        let owner_repo = ProjectReadRepositoryImpl::new(Arc::new(by_owner_db));
        assert!(owner_repo
            .find_by_owner(OwnerType::Personal, &Uuid::nil())
            .await?
            .is_empty());
        assert_eq!(
            owner_repo
                .find_by_owner(OwnerType::Personal, &owner_id)
                .await?
                .len(),
            1
        );
        assert!(owner_repo
            .find_by_owner(OwnerType::Organization, &owner_id)
            .await?
            .is_empty());
        assert!(owner_repo
            .find_by_owner(OwnerType::Personal, &owner_id)
            .await
            .is_err());
        assert!(owner_repo
            .find_by_owner(OwnerType::Personal, &owner_id)
            .await
            .is_err());
        Ok(())
    }

    #[tokio::test]
    async fn list_count_and_owners_install_rls_scopes() -> Result<(), Box<dyn std::error::Error>> {
        use manifesto_domain::port::ProjectListFilters;
        use std::collections::{BTreeMap as StdMap, BTreeSet};

        let viewer = Uuid::new_v4();
        let org_id = Uuid::new_v4();
        let proj_id = Uuid::new_v4();
        let row = sample_row(proj_id, viewer);
        let rls = |v: String| {
            vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(v),
            )])]
        };
        let mut dir = StdMap::new();
        dir.insert(org_id, BTreeSet::from([proj_id]));
        let filters = ProjectListFilters {
            viewer_user_id: Some(viewer),
            owner_type: Some(OwnerType::Organization),
            owner_id: Some(org_id),
            org_viewer_ids: vec![org_id],
            org_admin_ids: vec![],
            directory: Some(Arc::new(dir)),
            page_size: 10,
            ..ProjectListFilters::default()
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([(
                "owner_id".to_owned(),
                sea_orm::Value::from(org_id),
            )])]])
            .append_query_results([rls(viewer.to_string())])
            .append_query_results([vec![BTreeMap::from([(
                "project_id".to_owned(),
                sea_orm::Value::from(proj_id),
            )])]])
            .append_query_results([rls(format!("{{{org_id}}}"))])
            .append_query_results([rls(format!("{{{proj_id}}}"))])
            .append_query_results([vec![row]])
            .append_query_results([rls(viewer.to_string())])
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .append_query_results([rls(format!("{{{org_id}}}"))])
            .append_query_results([rls(format!("{{{proj_id}}}"))])
            .append_query_results([vec![BTreeMap::from([(
                "num_items".to_owned(),
                sea_orm::Value::from(1_i64),
            )])]])
            .into_connection();
        let repo = ProjectReadRepositoryImpl::new(Arc::new(db));
        assert_eq!(
            repo.organization_owners(&filters, None).await?,
            vec![org_id]
        );
        assert_eq!(repo.list_with_filters(filters.clone()).await?.len(), 1);
        assert_eq!(repo.count_with_filters(filters).await?, 1);
        Ok(())
    }

    #[tokio::test]
    async fn project_write_repo_scopes_save_delete_and_exists(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use super::{ProjectMapper, ProjectWriteRepositoryImpl};
        use manifesto_domain::port::ProjectWriteRepository;
        use sea_orm::MockExecResult;

        let proj_id = Uuid::new_v4();
        let owner_id = Uuid::new_v4();
        let row = sample_row(proj_id, owner_id);
        let domain = ProjectMapper::to_domain(row.clone())?;
        let owner_scope = vec![BTreeMap::from([(
            "owner_scope".to_owned(),
            sea_orm::Value::from(owner_id.to_string()),
        )])];
        let proj_scope = vec![BTreeMap::from([(
            "project_scope".to_owned(),
            sea_orm::Value::from(proj_id.to_string()),
        )])];
        let rls_owner = vec![BTreeMap::from([(
            "rls_scope".to_owned(),
            sea_orm::Value::from(owner_id.to_string()),
        )])];
        let cnt = vec![BTreeMap::from([(
            "num_items".to_owned(),
            sea_orm::Value::from(1_i64),
        )])];
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([owner_scope])
            .append_query_results([proj_scope.clone()])
            .append_query_results([Vec::<projects::Model>::new()])
            .append_query_results([vec![row.clone()]])
            .append_query_results([proj_scope.clone()])
            .append_query_results([vec![row]])
            .append_query_results([rls_owner])
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 1,
            }])
            .append_query_results([proj_scope])
            .append_query_results([cnt])
            .into_connection();
        let w = ProjectWriteRepositoryImpl::new(Arc::new(db));
        assert_eq!(w.save(&domain).await?.id, proj_id);
        assert!(w.delete_by_id(&Uuid::nil()).await.is_err());
        w.delete_by_id(&proj_id).await?;
        assert!(!w.exists_by_id(&Uuid::nil()).await?);
        assert!(w.exists_by_id(&proj_id).await?);
        Ok(())
    }

    #[tokio::test]
    async fn begin_list_read_txn_fails_closed_on_rls_errors() {
        use manifesto_domain::port::ProjectListFilters;

        let viewer = Uuid::new_v4();
        let org = Uuid::new_v4();
        let proj = Uuid::new_v4();
        let rls = |v: String| {
            vec![BTreeMap::from([(
                "rls_scope".to_owned(),
                sea_orm::Value::from(v),
            )])]
        };
        let filters = ProjectListFilters {
            viewer_user_id: Some(viewer),
            org_viewer_ids: vec![org],
            page_size: 10,
            ..ProjectListFilters::default()
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_errors([DbErr::Custom("viewer scope fail".into())])
            .append_query_results([rls(viewer.to_string())])
            .append_query_errors([DbErr::Custom("members query fail".into())])
            .append_query_results([rls(viewer.to_string())])
            .append_query_results([vec![BTreeMap::from([(
                "project_id".to_owned(),
                sea_orm::Value::from(proj),
            )])]])
            .append_query_errors([DbErr::Custom("org scope fail".into())])
            .append_query_results([rls(viewer.to_string())])
            .append_query_results([vec![BTreeMap::from([(
                "project_id".to_owned(),
                sea_orm::Value::from(proj),
            )])]])
            .append_query_results([rls(format!("{{{org}}}"))])
            .append_query_errors([DbErr::Custom("proj scope fail".into())])
            .into_connection();
        let repo = ProjectReadRepositoryImpl::new(Arc::new(db));
        for _ in 0..4 {
            assert!(repo.count_with_filters(filters.clone()).await.is_err());
        }
    }

    #[test]
    fn search_filter_escapes_sql_like_wildcards_and_backslashes() {
        use super::{escape_like_pattern, visible_projects};
        use manifesto_domain::port::ProjectListFilters;
        use sea_orm::QueryTrait as _;

        assert_eq!(
            escape_like_pattern(r"100%_real\name"),
            r"%100\%\_real\\name%"
        );
        let filters = ProjectListFilters {
            search: Some(r"100%_real\name".to_owned()),
            ..ProjectListFilters::default()
        };
        let sql = visible_projects(&filters)
            .expect("query")
            .build(DbBackend::Postgres)
            .to_string();
        assert!(
            sql.contains(r"ESCAPE E'\\'") || sql.contains(r"ESCAPE '\'"),
            "expected LIKE ESCAPE clause in {sql}"
        );
        assert!(
            sql.contains(r"%100\\%\\_real\\\\name%"),
            "expected escaped LIKE pattern in {sql}"
        );
    }
}
