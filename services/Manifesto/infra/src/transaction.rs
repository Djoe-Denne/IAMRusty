use crate::authorization::{Change, Focus};
use crate::repository::project_publication;
use async_trait::async_trait;
use manifesto_application::{ApplicationError, ProjectAuthorizationUnitOfWork};
use manifesto_domain::entity::{Permission, Project, ProjectMember, Resource, RolePermission};
use manifesto_domain::value_objects::PermissionLevel;
use rustycog::core::error::DomainError;
use rustycog::db::DbConnectionPool;
use rustycog::events::DomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Statement,
};
use std::str::FromStr;

use crate::repository::entity::{prelude::ProjectMembers, project_members};
use crate::repository::{
    MemberMapper, MemberWriteRepositoryImpl, PermissionReadRepositoryImpl,
    ProjectMemberRolePermissionWriteRepositoryImpl, ProjectWriteRepositoryImpl,
    ResourceReadRepositoryImpl, ResourceWriteRepositoryImpl, RolePermissionReadRepositoryImpl,
    RolePermissionWriteRepositoryImpl,
};

#[derive(Clone)]
pub struct ProjectAuthorizationUnitOfWorkImpl {
    db: DbConnectionPool,
    outbox: OutboxRecorder,
    wake: Option<authorization_journal::wake::WakePublisher>,
}

impl ProjectAuthorizationUnitOfWorkImpl {
    pub const fn new(db: DbConnectionPool, outbox: OutboxRecorder) -> Self {
        Self {
            db,
            outbox,
            wake: None,
        }
    }

    #[must_use]
    pub fn with_wake(mut self, wake: Option<authorization_journal::wake::WakePublisher>) -> Self {
        self.wake = wake;
        self
    }

    async fn finish_and_wake<T>(
        &self,
        txn: sea_orm::DatabaseTransaction,
        result: Result<T, ApplicationError>,
    ) -> Result<T, ApplicationError> {
        let out = finish_txn(txn, result).await?;
        if let Some(wake) = &self.wake {
            wake.signal_and_await_local(std::time::Duration::from_millis(50))
                .await;
        }
        Ok(out)
    }

    async fn begin_scoped_for_project(
        &self,
        project: &Project,
    ) -> Result<sea_orm::DatabaseTransaction, ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        scope_project_txn(
            &txn,
            Some((project.owner_type, project.owner_id)),
            project.id,
        )
        .await?;
        Ok(txn)
    }

    async fn begin_scoped_for_project_id(
        &self,
        project_id: uuid::Uuid,
    ) -> Result<sea_orm::DatabaseTransaction, ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        scope_project_txn(&txn, None, project_id).await?;
        Ok(txn)
    }
}

async fn scope_project_txn(
    txn: &sea_orm::DatabaseTransaction,
    owner: Option<(manifesto_domain::value_objects::OwnerType, uuid::Uuid)>,
    project_id: uuid::Uuid,
) -> Result<(), ApplicationError> {
    if let Some((owner_type, owner_id)) = owner {
        install_owner_rls_scope(txn, owner_type, owner_id).await?;
    }
    tenant_vault::set_project_scope(txn, project_id)
        .await
        .map_err(|_| ApplicationError::Internal("failed to install project RLS scope".into()))
}

async fn install_owner_rls_scope(
    txn: &sea_orm::DatabaseTransaction,
    owner_type: manifesto_domain::value_objects::OwnerType,
    owner_id: uuid::Uuid,
) -> Result<(), ApplicationError> {
    if owner_id.is_nil() {
        return Err(ApplicationError::Validation("Invalid project owner".into()));
    }
    let setting = match owner_type {
        manifesto_domain::value_objects::OwnerType::Organization => "app.current_org_id",
        manifesto_domain::value_objects::OwnerType::Personal => "app.current_user_id",
    };
    let owner = owner_id.to_string();
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config($1, $2, true) AS owner_scope",
            [setting.into(), owner.as_str().into()],
        ))
        .await
        .map_err(|_| ApplicationError::Internal("failed to install owner RLS scope".into()))?
        .ok_or_else(|| ApplicationError::Internal("missing owner RLS scope confirmation".into()))?;
    let installed: String = row
        .try_get("", "owner_scope")
        .map_err(|_| ApplicationError::Internal("invalid owner RLS scope confirmation".into()))?;
    if installed != owner {
        return Err(ApplicationError::Internal(
            "mismatched owner RLS scope confirmation".into(),
        ));
    }
    Ok(())
}

#[async_trait]
impl ProjectAuthorizationUnitOfWork for ProjectAuthorizationUnitOfWorkImpl {
    async fn create_project_with_owner_permissions(
        &self,
        project: Project,
        owner_member: ProjectMember,
        owner_resource_names: &[&str],
        event: Box<dyn DomainEvent>,
    ) -> Result<(Project, ProjectMember), ApplicationError> {
        let txn = self.begin_scoped_for_project(&project).await?;

        let result = async {
            if owner_member.project_id != project.id {
                return Err(ApplicationError::Validation("Invalid owner project".into()));
            }
            let change = Change::created(project.id);
            let created_project =
                ProjectWriteRepositoryImpl::insert_with_connection(&txn, &project).await?;
            project_publication::confirm(&txn, &created_project).await?;
            let owner_member = insert_member(&txn, &owner_member).await?;

            for resource_name in owner_resource_names {
                let role_permission =
                    get_or_create_role_permission(&txn, created_project.id, resource_name, "owner")
                        .await?;

                ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
                    &txn,
                    &owner_member.id,
                    &role_permission,
                )
                .await?;
            }

            change.record(&txn, &self.outbox, &[event]).await?;

            Ok::<_, ApplicationError>((created_project, owner_member))
        }
        .await;

        self.finish_and_wake(txn, result).await
    }

    async fn save_project_with_events(
        &self,
        project: Project,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<Project, ApplicationError> {
        let txn = self.begin_scoped_for_project(&project).await?;

        let result = async {
            let expected_revision = expected_persisted_revision(project.revision);
            let existing =
                lock_project_revision(&txn, project.id, expected_revision, project.revision == 0)
                    .await?;
            let change =
                Change::lifecycle(&txn, project.id, project.status.as_str() == "suspended").await?;
            let saved = if existing {
                ProjectWriteRepositoryImpl::save_with_connection(&txn, &project).await?
            } else {
                ProjectWriteRepositoryImpl::insert_with_connection(&txn, &project).await?
            };
            project_publication::confirm(&txn, &saved).await?;
            if project.status.as_str() != "active" {
                crate::apparatus_runtime::runtime_control::close_project_in_transaction(
                    &txn, project.id, false,
                )
                .await
                .map_err(|_| {
                    ApplicationError::Internal("runtime project fence failed".to_owned())
                })?;
            }
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(saved)
        }
        .await;

        self.finish_and_wake(txn, result).await
    }

    async fn save_member_with_permission_and_event(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        member_limit: u32,
        event: Box<dyn DomainEvent>,
    ) -> Result<ProjectMember, ApplicationError> {
        let txn = self.begin_scoped_for_project_id(member.project_id).await?;

        let result = async {
            lock_project_for_member_change(&txn, member.project_id, member.user_id, member_limit)
                .await?;
            let change = member_change(&txn, &member).await?;
            let saved_member = insert_member(&txn, &member).await?;
            let role_permission = get_or_create_role_permission(
                &txn,
                saved_member.project_id,
                resource_name,
                permission,
            )
            .await?;
            ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
                &txn,
                &saved_member.id,
                &role_permission,
            )
            .await?;
            change.record(&txn, &self.outbox, &[event]).await?;
            Ok::<_, ApplicationError>(saved_member)
        }
        .await;

        self.finish_and_wake(txn, result).await
    }

    async fn restore_or_insert_member_with_permission_and_event(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        member_limit: u32,
        added_by: uuid::Uuid,
    ) -> Result<ProjectMember, ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_row(&txn, member.project_id).await?;
            if let Some(active) =
                find_active_member_row(&txn, member.project_id, member.user_id).await?
            {
                return Err(ApplicationError::AlreadyExists(format!(
                    "User {} is already a member of project {}",
                    active.user_id, active.project_id
                )));
            }
            let change = member_change(&txn, &member).await?;
            let saved = if let Some(mut restorable) =
                find_restorable_member(&txn, member.project_id, member.user_id).await?
            {
                enforce_member_quota(&txn, member.project_id, member_limit).await?;
                restorable
                    .restore(chrono::Utc::now())
                    .map_err(ApplicationError::from)?;
                let saved =
                    MemberWriteRepositoryImpl::save_with_connection(&txn, &restorable).await?;
                replace_member_grants(&txn, &saved, resource_name, permission).await?;
                saved
            } else {
                enforce_member_quota(&txn, member.project_id, member_limit).await?;
                let saved = insert_member(&txn, &member).await?;
                replace_member_grants(&txn, &saved, resource_name, permission).await?;
                saved
            };
            let event = manifesto_events::ManifestoDomainEvent::MemberAdded(
                manifesto_events::MemberAddedEvent::new(
                    saved.project_id,
                    saved.id,
                    saved.user_id,
                    permission.to_string(),
                    resource_name.to_string(),
                    added_by,
                    saved.added_at,
                ),
            );
            let boxed: Box<dyn DomainEvent> = event.into();
            change.record(&txn, &self.outbox, &[boxed]).await?;
            load_member_permissions(&txn, saved).await
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn delete_project_with_events(
        &self,
        project: Project,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError> {
        let txn = self.begin_scoped_for_project(&project).await?;
        let result = async {
            lock_project_revision(&txn, project.id, project.revision, false).await?;
            let change = Change::capture(&txn, project.id, Focus::All).await?;
            crate::apparatus_runtime::runtime_control::close_project_in_transaction(
                &txn, project.id, true,
            )
            .await
            .map_err(|_| {
                ApplicationError::Internal("runtime project tombstone failed".to_owned())
            })?;
            ProjectWriteRepositoryImpl::delete_by_id_with_connection(&txn, &project.id).await?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(())
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn replace_member_permissions_with_events(
        &self,
        member: ProjectMember,
        grants: &[(String, String)],
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<ProjectMember, ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_row(&txn, member.project_id).await?;
            let member =
                require_active_locked_member(&txn, member.project_id, member.user_id).await?;
            let change = member_change(&txn, &member).await?;
            ProjectMemberRolePermissionWriteRepositoryImpl::revoke_all_for_member_with_connection(
                &txn, &member.id,
            )
            .await?;
            for (resource_name, permission) in grants {
                let role_permission = get_or_create_role_permission(
                    &txn,
                    member.project_id,
                    resource_name,
                    permission,
                )
                .await?;
                ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
                    &txn,
                    &member.id,
                    &role_permission,
                )
                .await?;
            }
            let saved = MemberWriteRepositoryImpl::save_with_connection(&txn, &member).await?;
            change.record(&txn, &self.outbox, &events).await?;
            load_member_permissions(&txn, saved).await
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn remove_member_with_events(
        &self,
        member: ProjectMember,
        grace_period_days: i64,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_row(&txn, member.project_id).await?;
            let mut member =
                require_active_locked_member(&txn, member.project_id, member.user_id).await?;
            let change = member_change(&txn, &member).await?;
            member.remove(None, Some(grace_period_days));
            MemberWriteRepositoryImpl::save_with_connection(&txn, &member).await?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(())
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn grant_permission_with_events(
        &self,
        member: ProjectMember,
        resource_name: &str,
        permission: &str,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<ProjectMember, ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_row(&txn, member.project_id).await?;
            let member =
                require_active_locked_member(&txn, member.project_id, member.user_id).await?;
            let change = member_change(&txn, &member).await?;
            let role_permission =
                get_or_create_role_permission(&txn, member.project_id, resource_name, permission)
                    .await?;
            ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
                &txn,
                &member.id,
                &role_permission,
            )
            .await?;
            let saved = MemberWriteRepositoryImpl::save_with_connection(&txn, &member).await?;
            change.record(&txn, &self.outbox, &events).await?;
            load_member_permissions(&txn, saved).await
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn revoke_permission_with_events(
        &self,
        member: ProjectMember,
        role_permission_id: uuid::Uuid,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_row(&txn, member.project_id).await?;
            let member =
                require_active_locked_member(&txn, member.project_id, member.user_id).await?;
            let change = member_change(&txn, &member).await?;
            ProjectMemberRolePermissionWriteRepositoryImpl::revoke_with_connection(
                &txn,
                &member.id,
                &role_permission_id,
            )
            .await?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(())
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn transfer_ownership_with_events(
        &self,
        project: Project,
        current_owner: ProjectMember,
        new_owner: ProjectMember,
        personal_project_limit: u32,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(Project, ProjectMember, ProjectMember), ApplicationError> {
        let txn =
            self.db.begin_write_transaction().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to begin transaction: {e}"))
            })?;
        let result = async {
            lock_project_revision(
                &txn,
                project.id,
                expected_persisted_revision(project.revision),
                false,
            )
            .await?;
            if project.owner_type == manifesto_domain::value_objects::OwnerType::Personal {
                enforce_personal_quota_for_transfer(
                    &txn,
                    project.id,
                    new_owner.user_id,
                    personal_project_limit,
                )
                .await?;
            }
            let mut current_owner =
                require_active_locked_member(&txn, project.id, current_owner.user_id).await?;
            let mut new_owner =
                require_active_locked_member(&txn, project.id, new_owner.user_id).await?;
            let change = Change::capture(&txn, project.id, Focus::All).await?;
            current_owner.is_owner = false;
            new_owner.is_owner = true;
            demote_owner_permissions(&txn, &current_owner).await?;
            for resource in ["project", "component", "member"] {
                let role_permission =
                    get_or_create_role_permission(&txn, project.id, resource, "owner").await?;
                let already_has = new_owner.role_permissions.iter().any(|rp| {
                    rp.role_permission
                        .resource
                        .name
                        .eq_ignore_ascii_case(resource)
                        && rp.role_permission.permission.level == PermissionLevel::Owner
                });
                if !already_has {
                    ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
                        &txn,
                        &new_owner.id,
                        &role_permission,
                    )
                    .await?;
                }
            }
            let saved_project =
                ProjectWriteRepositoryImpl::save_with_connection(&txn, &project).await?;
            let current_owner =
                MemberWriteRepositoryImpl::save_with_connection(&txn, &current_owner).await?;
            let new_owner =
                MemberWriteRepositoryImpl::save_with_connection(&txn, &new_owner).await?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>((
                saved_project,
                load_member_permissions(&txn, current_owner).await?,
                load_member_permissions(&txn, new_owner).await?,
            ))
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn save_component_with_events(
        &self,
        project_id: uuid::Uuid,
        component: manifesto_domain::entity::ProjectComponent,
        create_acl: bool,
        attach: manifesto_application::ManagedBindingAttach,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<manifesto_domain::entity::ProjectComponent, ApplicationError> {
        let txn = self.begin_scoped_for_project_id(project_id).await?;
        let result = async {
            lock_project_row(&txn, project_id).await?;
            if component.project_id != project_id {
                return Err(ApplicationError::Validation(
                    "Invalid component project".into(),
                ));
            }
            lock_component(&txn, project_id, component.id, create_acl).await?;
            let change = Change::capture(&txn, project_id, Focus::Component(component.id)).await?;
            if create_acl {
                ResourceWriteRepositoryImpl::create_for_component_instance_with_connection(
                    &txn,
                    &component.id,
                )
                .await?;
            }
            let saved = crate::repository::ComponentWriteRepositoryImpl::save_with_connection(
                &txn, &component,
            )
            .await?;
            if create_acl {
                // Create managed: desired_generation=1, next_retry_at=now(), même txn ACL + outbox.
                crate::apparatus_outbox::insert_managed_binding(
                    &txn,
                    component.id,
                    attach.digest,
                    attach.declared_capabilities,
                )
                .await
                .map_err(|e| {
                    ApplicationError::Internal(format!("failed to record apparatus binding: {e}"))
                })?;
            } else {
                crate::apparatus_outbox::bump_managed_desired_generation(&txn, component.id)
                    .await
                    .map_err(|e| {
                        ApplicationError::Internal(format!(
                            "failed to bump apparatus desired_generation: {e}"
                        ))
                    })?;
            }
            crate::apparatus_runtime::runtime_control::fence_business_change(
                &txn,
                project_id,
                component.id,
                false,
            )
            .await
            .map_err(|_| ApplicationError::Internal("runtime binding fence failed".to_owned()))?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(saved)
        }
        .await;
        self.finish_and_wake(txn, result).await
    }

    async fn delete_component_with_events(
        &self,
        project_id: uuid::Uuid,
        component_id: uuid::Uuid,
        events: Vec<Box<dyn DomainEvent>>,
    ) -> Result<(), ApplicationError> {
        let txn = self.begin_scoped_for_project_id(project_id).await?;
        let result = async {
            lock_project_row(&txn, project_id).await?;
            lock_component(&txn, project_id, component_id, false).await?;
            let change = Change::capture(&txn, project_id, Focus::Component(component_id)).await?;
            let migrated = crate::apparatus_runtime::runtime_control::fence_business_change(
                &txn,
                project_id,
                component_id,
                true,
            )
            .await
            .map_err(|_| {
                ApplicationError::Internal("runtime binding tombstone failed".to_owned())
            })?;
            if let Some(row) = crate::apparatus_outbox::load_binding_cleanup_row(&txn, component_id)
                .await
                .map_err(|e| {
                    ApplicationError::Internal(format!("failed to read apparatus binding: {e}"))
                })?
            {
                if !migrated && crate::apparatus_outbox::cleanup_job_required(&row) {
                    crate::apparatus_outbox::insert_cleanup_job(
                        &txn,
                        component_id,
                        project_id,
                        row.desired_generation,
                        row.digest,
                    )
                    .await
                    .map_err(|e| {
                        ApplicationError::Internal(format!(
                            "failed to record apparatus cleanup job: {e}"
                        ))
                    })?;
                }
            }
            crate::repository::ComponentWriteRepositoryImpl::delete_with_connection(
                &txn,
                &component_id,
            )
            .await?;
            ResourceWriteRepositoryImpl::delete_by_id_with_connection(
                &txn,
                &component_id.to_string(),
            )
            .await?;
            change.record(&txn, &self.outbox, &events).await?;
            Ok::<_, ApplicationError>(())
        }
        .await;
        self.finish_and_wake(txn, result).await
    }
}

const fn expected_persisted_revision(in_memory_revision: i64) -> i64 {
    if in_memory_revision == 0 {
        0
    } else {
        in_memory_revision - 1
    }
}

async fn lock_project_revision<C>(
    db: &C,
    project_id: uuid::Uuid,
    expected_revision: i64,
    allow_initial_insert: bool,
) -> Result<bool, ApplicationError>
where
    C: ConnectionTrait,
{
    let locked = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM projects WHERE id = $1 AND revision = $2 FOR UPDATE",
            [project_id.into(), expected_revision.into()],
        ))
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to lock project at revision: {error}"))
        })?;
    if locked.is_some() {
        return Ok(true);
    }
    if allow_initial_insert
        && expected_revision == 0
        && db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM projects WHERE id = $1 FOR UPDATE",
                [project_id.into()],
            ))
            .await
            .map_err(|error| {
                ApplicationError::Internal(format!("failed to lock project: {error}"))
            })?
            .is_none()
    {
        return Ok(false);
    }
    Err(ApplicationError::Conflict(
        "Project was modified concurrently; reload it before updating".to_string(),
    ))
}

async fn lock_project_for_member_change<C>(
    db: &C,
    project_id: uuid::Uuid,
    user_id: uuid::Uuid,
    member_limit: u32,
) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    let locked = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM projects WHERE id = $1 FOR UPDATE",
            [project_id.into()],
        ))
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to lock project for member change: {error}"))
        })?;
    if locked.is_none() {
        return Err(ApplicationError::from(DomainError::entity_not_found(
            "Project",
            &project_id.to_string(),
        )));
    }

    let existing_member = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::UserId.eq(user_id))
        .filter(project_members::Column::RemovedAt.is_null())
        .one(db)
        .await
        .map_err(|error| ApplicationError::Internal(format!("failed to check member: {error}")))?;
    if existing_member.is_some() {
        return Err(ApplicationError::AlreadyExists(format!(
            "User {user_id} is already a member of project {project_id}"
        )));
    }

    let active_members = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::RemovedAt.is_null())
        .count(db)
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to count active project members: {error}"))
        })?;
    if active_members >= u64::from(member_limit) {
        return Err(ApplicationError::Validation(format!(
            "Project {project_id} has reached the maximum number of members ({member_limit})"
        )));
    }
    Ok(())
}

async fn get_or_create_role_permission<C>(
    db: &C,
    project_id: uuid::Uuid,
    resource_name: &str,
    permission_level: &str,
) -> Result<RolePermission, DomainError>
where
    C: sea_orm::ConnectionTrait,
{
    if let Some(existing) =
        RolePermissionReadRepositoryImpl::find_by_project_resource_permission_with_connection(
            db,
            &project_id,
            resource_name,
            permission_level,
        )
        .await?
    {
        return Ok(existing);
    }

    if let Ok(component_id) = uuid::Uuid::parse_str(resource_name) {
        let owns_component = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM project_components WHERE id = $1 AND project_id = $2",
                [component_id.into(), project_id.into()],
            ))
            .await
            .map_err(|error| {
                DomainError::internal_error(&format!(
                    "failed to verify component ownership: {error}"
                ))
            })?
            .is_some();
        if !owns_component {
            return Err(DomainError::entity_not_found("Resource", resource_name));
        }
    }

    let permission =
        PermissionReadRepositoryImpl::find_by_level_with_connection(db, permission_level)
            .await?
            .ok_or_else(|| DomainError::entity_not_found("Permission", permission_level))?;
    let resource = ResourceReadRepositoryImpl::find_by_id_with_connection(db, resource_name)
        .await?
        .ok_or_else(|| DomainError::entity_not_found("Resource", resource_name))?;

    let role_permission = RolePermission {
        id: None,
        name: None,
        project_id,
        permission: normalize_permission(&permission)?,
        resource: normalize_resource(resource),
        created_at: None,
    };

    RolePermissionWriteRepositoryImpl::create_with_connection(db, &role_permission).await
}

fn normalize_permission(permission: &Permission) -> Result<Permission, DomainError> {
    // Keep construction explicit so malformed seeded data fails before write.
    let level = PermissionLevel::from_str(permission.level.to_str())?;
    Ok(Permission {
        level,
        created_at: permission.created_at,
    })
}

const fn normalize_resource(resource: Resource) -> Resource {
    resource
}

async fn finish_txn<T>(
    txn: sea_orm::DatabaseTransaction,
    result: Result<T, ApplicationError>,
) -> Result<T, ApplicationError> {
    match result {
        Ok(value) => {
            txn.commit().await.map_err(|e| {
                ApplicationError::Internal(format!("failed to commit transaction: {e}"))
            })?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback_error) = txn.rollback().await {
                tracing::error!("failed to rollback Manifesto AuthZ transaction: {rollback_error}");
            }
            Err(error)
        }
    }
}

async fn member_change(
    txn: &sea_orm::DatabaseTransaction,
    member: &ProjectMember,
) -> Result<Change, ApplicationError> {
    Change::capture(txn, member.project_id, Focus::Account(member.user_id)).await
}

async fn insert_member(
    txn: &sea_orm::DatabaseTransaction,
    member: &ProjectMember,
) -> Result<ProjectMember, ApplicationError> {
    let row = MemberMapper::to_active_model(member)
        .insert(txn)
        .await
        .map_err(|_| ApplicationError::Internal("Failed to insert project member".into()))?;
    Ok(MemberMapper::to_domain(row)?)
}

async fn lock_component(
    txn: &sea_orm::DatabaseTransaction,
    project: uuid::Uuid,
    component: uuid::Uuid,
    creating: bool,
) -> Result<(), ApplicationError> {
    use crate::repository::entity::project_components;

    let row = project_components::Entity::find_by_id(component)
        .lock_exclusive()
        .one(txn)
        .await
        .map_err(|_| ApplicationError::Internal("Failed to lock component".into()))?;
    match (row, creating) {
        (None, true) => Ok(()),
        (Some(existing), false) if existing.project_id == project => Ok(()),
        _ => Err(ApplicationError::Conflict(
            "Component ownership changed".into(),
        )),
    }
}

pub(crate) async fn lock_project_row<C>(
    db: &C,
    project_id: uuid::Uuid,
) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    let locked = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM projects WHERE id = $1 FOR UPDATE",
            [project_id.into()],
        ))
        .await
        .map_err(|error| ApplicationError::Internal(format!("failed to lock project: {error}")))?;
    if locked.is_none() {
        return Err(ApplicationError::from(DomainError::entity_not_found(
            "Project",
            &project_id.to_string(),
        )));
    }
    Ok(())
}

async fn find_active_member_row<C>(
    db: &C,
    project_id: uuid::Uuid,
    user_id: uuid::Uuid,
) -> Result<Option<ProjectMember>, ApplicationError>
where
    C: ConnectionTrait,
{
    let model = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::UserId.eq(user_id))
        .filter(project_members::Column::RemovedAt.is_null())
        .lock_exclusive()
        .one(db)
        .await
        .map_err(|error| ApplicationError::Internal(format!("failed to check member: {error}")))?;
    match model {
        Some(model) => Ok(Some(
            load_member_permissions(db, MemberMapper::to_domain(model)?).await?,
        )),
        None => Ok(None),
    }
}

async fn find_restorable_member<C>(
    db: &C,
    project_id: uuid::Uuid,
    user_id: uuid::Uuid,
) -> Result<Option<ProjectMember>, ApplicationError>
where
    C: ConnectionTrait,
{
    let model = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::UserId.eq(user_id))
        .filter(project_members::Column::RemovedAt.is_not_null())
        .filter(project_members::Column::GracePeriodEndsAt.gt(chrono::Utc::now()))
        .order_by_desc(project_members::Column::RemovedAt)
        .lock_exclusive()
        .one(db)
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to load restorable member: {error}"))
        })?;
    match model {
        Some(model) => Ok(Some(
            load_member_permissions(db, MemberMapper::to_domain(model)?).await?,
        )),
        None => Ok(None),
    }
}

async fn enforce_member_quota<C>(
    db: &C,
    project_id: uuid::Uuid,
    member_limit: u32,
) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    let active_members = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::RemovedAt.is_null())
        .count(db)
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to count active project members: {error}"))
        })?;
    if active_members >= u64::from(member_limit) {
        return Err(ApplicationError::Validation(format!(
            "Project {project_id} has reached the maximum number of members ({member_limit})"
        )));
    }
    Ok(())
}

async fn load_member_permissions<C>(
    db: &C,
    mut member: ProjectMember,
) -> Result<ProjectMember, ApplicationError>
where
    C: ConnectionTrait,
{
    member.role_permissions =
        ProjectMemberRolePermissionWriteRepositoryImpl::find_by_member_with_connection(
            db, &member.id,
        )
        .await?;
    Ok(member)
}

async fn demote_owner_permissions<C>(db: &C, member: &ProjectMember) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    for grant in &member.role_permissions {
        if grant.role_permission.permission.level != PermissionLevel::Owner {
            continue;
        }
        let Some(role_permission_id) = grant.role_permission.id else {
            continue;
        };
        ProjectMemberRolePermissionWriteRepositoryImpl::revoke_with_connection(
            db,
            &member.id,
            &role_permission_id,
        )
        .await?;
        let resource_name = grant.role_permission.resource.name.clone();
        let admin =
            get_or_create_role_permission(db, member.project_id, &resource_name, "admin").await?;
        ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
            db, &member.id, &admin,
        )
        .await?;
    }
    Ok(())
}

async fn replace_member_grants<C>(
    db: &C,
    member: &ProjectMember,
    resource_name: &str,
    permission: &str,
) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    ProjectMemberRolePermissionWriteRepositoryImpl::revoke_all_for_member_with_connection(
        db, &member.id,
    )
    .await?;
    let role_permission =
        get_or_create_role_permission(db, member.project_id, resource_name, permission).await?;
    ProjectMemberRolePermissionWriteRepositoryImpl::grant_known_with_connection(
        db,
        &member.id,
        &role_permission,
    )
    .await?;
    Ok(())
}

async fn require_active_locked_member<C>(
    db: &C,
    project_id: uuid::Uuid,
    user_id: uuid::Uuid,
) -> Result<ProjectMember, ApplicationError>
where
    C: ConnectionTrait,
{
    find_active_member_row(db, project_id, user_id)
        .await?
        .ok_or_else(|| {
            ApplicationError::from(DomainError::permission_denied(
                "Caller is not an active project member",
            ))
        })
}

async fn enforce_personal_quota_for_transfer<C>(
    db: &C,
    project_id: uuid::Uuid,
    new_owner_id: uuid::Uuid,
    personal_project_limit: u32,
) -> Result<(), ApplicationError>
where
    C: ConnectionTrait,
{
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r"
            SELECT id
            FROM projects
            WHERE owner_type = 'personal' AND owner_id = $1 AND id <> $2
            FOR UPDATE
            ",
            [new_owner_id.into(), project_id.into()],
        ))
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to lock personal projects: {error}"))
        })?;
    if rows.len() >= personal_project_limit as usize {
        return Err(ApplicationError::Validation(format!(
            "Project quota exceeded for personal owner {new_owner_id}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod rls_scope_tests {
    use super::{install_owner_rls_scope, scope_project_txn};
    use manifesto_domain::value_objects::OwnerType;
    use sea_orm::{DbBackend, MockDatabase, TransactionTrait as _};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn row_str(col: &str, value: &str) -> BTreeMap<String, sea_orm::Value> {
        BTreeMap::from([(col.to_owned(), sea_orm::Value::from(value.to_owned()))])
    }

    #[tokio::test]
    async fn install_owner_rls_scope_covers_org_personal_nil_and_readback_mismatch() {
        let org = Uuid::new_v4();
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();
        let project = Uuid::new_v4();

        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row_str("owner_scope", &org.to_string())],
                vec![row_str("owner_scope", &user.to_string())],
                vec![row_str("owner_scope", &other.to_string())],
                vec![],
                vec![row_str("owner_scope", &org.to_string())],
                vec![row_str("project_scope", &project.to_string())],
                vec![row_str("project_scope", &project.to_string())],
            ])
            .into_connection();
        let txn = db.begin().await.unwrap();
        assert!(
            install_owner_rls_scope(&txn, OwnerType::Organization, Uuid::nil())
                .await
                .is_err()
        );
        assert!(install_owner_rls_scope(&txn, OwnerType::Organization, org)
            .await
            .is_ok());
        assert!(install_owner_rls_scope(&txn, OwnerType::Personal, user)
            .await
            .is_ok());
        assert!(install_owner_rls_scope(&txn, OwnerType::Personal, user)
            .await
            .is_err());
        assert!(install_owner_rls_scope(&txn, OwnerType::Personal, user)
            .await
            .is_err());
        assert!(
            scope_project_txn(&txn, Some((OwnerType::Organization, org)), project)
                .await
                .is_ok()
        );
        assert!(scope_project_txn(&txn, None, project).await.is_ok());
        assert!(scope_project_txn(&txn, None, Uuid::nil()).await.is_err());
    }
}
