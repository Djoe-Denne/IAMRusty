//! Collect effective authorization edges while the project row is locked.
//! Request payloads and pre-transaction event snapshots are not evidence.
use async_trait::async_trait;
use authorization_journal::{
    writer, Audience, Delta, Error, Grant, Head, Level, OrganizationEvidence, OrganizationProof,
    Principal, Question, Root, Target,
};
use manifesto_application::ApplicationError;
use manifesto_events::exact_user_tuple;
use rustycog::{
    core::error::DomainError,
    events::DomainEvent,
    outbox::OutboxRecorder,
    permission::{
        Permission, PermissionAuthority, PermissionChecker, PermissionProof, PermissionRequest,
        PermissionScope, PrincipalPolicy, ResourceRef, RevalidatedDecision, ScopeVersion, Subject,
        SubjectKind,
    },
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait as _,
};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, RwLock},
};
use uuid::Uuid;

#[cfg(test)]
mod tests;

fn unavailable<T>(_: T) -> Error {
    Error::Unavailable
}

fn failure(error: Error) -> ApplicationError {
    ApplicationError::Internal(error.to_string())
}

#[derive(Clone, Copy)]
pub(crate) enum Focus {
    All,
    Hierarchy,
    Account(Uuid),
    Component(Uuid),
}

struct Header {
    organization: Option<Uuid>,
    status: String,
    visibility: String,
}

impl Header {
    async fn read(txn: &DatabaseTransaction, project: Uuid) -> Result<Option<Self>, Error> {
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT owner_type, owner_id, status, visibility FROM projects WHERE id=$1",
                [project.into()],
            ))
            .await
            .map_err(unavailable)?;
        let Some(row) = row else { return Ok(None) };
        let owner: String = row.try_get("", "owner_type").map_err(unavailable)?;
        let organization = match owner.as_str() {
            "personal" => None,
            "organization" => Some(row.try_get("", "owner_id").map_err(unavailable)?),
            _ => return Err(Error::Invalid),
        };
        let status: String = row.try_get("", "status").map_err(unavailable)?;
        let visibility: String = row.try_get("", "visibility").map_err(unavailable)?;
        if !matches!(
            status.as_str(),
            "active" | "suspended" | "archived" | "draft"
        ) || !matches!(visibility.as_str(), "private" | "public" | "internal")
        {
            return Err(Error::Invalid);
        }
        Ok(Some(Self {
            organization,
            status,
            visibility,
        }))
    }

    fn hierarchy(&self, result: &mut BTreeSet<Grant>) {
        if let Some(org) = self.organization {
            result.insert(Grant::OrganizationParent(org));
            if self.status == "active" && self.visibility == "internal" {
                result.insert(Grant::OrganizationViewers(org));
            }
        }
        if self.status == "active" && self.visibility == "public" {
            result.insert(Grant::Public);
        }
    }
}

fn user_grant(
    project: Uuid,
    account: Uuid,
    resource: &str,
    permission: &str,
    local_component: Option<Uuid>,
) -> Result<Grant, Error> {
    let tuple = exact_user_tuple(resource, permission, project, account).ok_or(Error::Invalid)?;
    match (tuple.object_type.as_str(), tuple.relation.as_str()) {
        ("project", "component_editor" | "component_viewer") if tuple.object_id == project => {
            Ok(Grant::Component {
                account,
                component: None,
                edit: tuple.relation == "component_editor",
            })
        }
        ("project", _) if tuple.object_id == project => Ok(Grant::Project {
            account,
            level: Level::parse(permission)?,
        }),
        ("component", "editor" | "viewer") if local_component == Some(tuple.object_id) => {
            Ok(Grant::Component {
                account,
                component: local_component,
                edit: tuple.relation == "editor",
            })
        }
        _ => Err(Error::Invalid),
    }
}

const fn allowed_during_suspension(grant: &Grant) -> bool {
    matches!(
        grant,
        Grant::OrganizationParent(_)
            | Grant::ComponentParent(_)
            | Grant::Project {
                level: Level::Admin | Level::Owner,
                ..
            }
    )
}

async fn membership(
    txn: &DatabaseTransaction,
    project: Uuid,
    account: Option<Uuid>,
    component: Option<Uuid>,
    grants: &mut BTreeSet<Grant>,
) -> Result<(), Error> {
    let rows = txn
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT m.user_id,m.is_owner,g.id AS link,r.project_id AS grant_project,
                    r.resource_id,p.level,c.id AS component
             FROM project_members m
             LEFT JOIN project_member_role_permissions g ON g.member_id=m.id
             LEFT JOIN role_permissions r ON r.id=g.role_permission_id
             LEFT JOIN permissions p ON p.id=r.permission_id
             LEFT JOIN project_components c
                ON c.project_id=m.project_id AND c.id::text=r.resource_id
             WHERE m.project_id=$1 AND m.removed_at IS NULL
               AND ($2::uuid IS NULL OR m.user_id=$2)
               AND ($3::uuid IS NULL OR r.resource_id=$3::uuid::text)",
            [project.into(), account.into(), component.into()],
        ))
        .await
        .map_err(unavailable)?;
    for row in rows {
        let user = row.try_get("", "user_id").map_err(unavailable)?;
        if component.is_none() && row.try_get("", "is_owner").map_err(unavailable)? {
            grants.insert(Grant::Project {
                account: user,
                level: Level::Owner,
            });
        }
        if row
            .try_get::<Option<Uuid>>("", "link")
            .map_err(unavailable)?
            .is_none()
        {
            continue;
        }
        if row
            .try_get::<Uuid>("", "grant_project")
            .map_err(unavailable)?
            != project
        {
            return Err(Error::Invalid);
        }
        let resource: String = row.try_get("", "resource_id").map_err(unavailable)?;
        let permission: String = row.try_get("", "level").map_err(unavailable)?;
        grants.insert(user_grant(
            project,
            user,
            &resource,
            &permission,
            row.try_get("", "component").map_err(unavailable)?,
        )?);
    }
    Ok(())
}

async fn grants(
    txn: &DatabaseTransaction,
    project: Uuid,
    header: Option<&Header>,
    focus: Focus,
) -> Result<BTreeSet<Grant>, Error> {
    let mut result = BTreeSet::new();
    let Some(header) = header else {
        return Ok(result);
    };
    if matches!(focus, Focus::All | Focus::Hierarchy) {
        header.hierarchy(&mut result);
    }
    let account = match focus {
        Focus::Account(id) => Some(id),
        _ => None,
    };
    let component = match focus {
        Focus::Component(id) => Some(id),
        _ => None,
    };
    if matches!(focus, Focus::All | Focus::Component(_)) {
        let rows = txn
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM project_components
                 WHERE project_id=$1 AND ($2::uuid IS NULL OR id=$2)",
                [project.into(), component.into()],
            ))
            .await
            .map_err(unavailable)?;
        for row in rows {
            result.insert(Grant::ComponentParent(
                row.try_get("", "id").map_err(unavailable)?,
            ));
        }
    }
    if !matches!(focus, Focus::Hierarchy) {
        membership(txn, project, account, component, &mut result).await?;
    }
    if header.status == "suspended" {
        result.retain(allowed_during_suspension);
    }
    Ok(result)
}

pub(crate) struct Change {
    project: Uuid,
    focus: Focus,
    before: BTreeSet<Grant>,
}

impl Change {
    pub(crate) const fn created(project: Uuid) -> Self {
        Self {
            project,
            focus: Focus::All,
            before: BTreeSet::new(),
        }
    }

    pub(crate) async fn capture(
        txn: &DatabaseTransaction,
        project: Uuid,
        focus: Focus,
    ) -> Result<Self, ApplicationError> {
        let header = Header::read(txn, project).await.map_err(failure)?;
        Self::from_header(txn, project, header.as_ref(), focus).await
    }

    pub(crate) async fn lifecycle(
        txn: &DatabaseTransaction,
        project: Uuid,
        suspended: bool,
    ) -> Result<Self, ApplicationError> {
        let header = Header::read(txn, project).await.map_err(failure)?;
        let focus = if header
            .as_ref()
            .is_some_and(|h| (h.status == "suspended") == suspended)
        {
            Focus::Hierarchy
        } else {
            Focus::All
        };
        Self::from_header(txn, project, header.as_ref(), focus).await
    }

    async fn from_header(
        txn: &DatabaseTransaction,
        project: Uuid,
        header: Option<&Header>,
        focus: Focus,
    ) -> Result<Self, ApplicationError> {
        Ok(Self {
            project,
            focus,
            before: grants(txn, project, header, focus).await.map_err(failure)?,
        })
    }

    pub(crate) async fn record(
        self,
        txn: &DatabaseTransaction,
        outbox: &OutboxRecorder,
        events: &[Box<dyn DomainEvent>],
    ) -> Result<(), ApplicationError> {
        let header = Header::read(txn, self.project).await.map_err(failure)?;
        let after = grants(txn, self.project, header.as_ref(), self.focus)
            .await
            .map_err(failure)?;
        let audience = match self.focus {
            Focus::Account(id) => Audience::Account(id),
            _ => Audience::All,
        };
        let events: Vec<&dyn DomainEvent> = events.iter().map(AsRef::as_ref).collect();
        writer::record(
            txn,
            outbox,
            Root::Project(self.project),
            audience,
            Delta::between(&self.before, &after),
            &events,
        )
        .await
        .map_err(|error| {
            ApplicationError::Internal(format!("failed to record AuthZ outbox event: {error}"))
        })
    }
}

fn decode_owner_org(row: &sea_orm::QueryResult) -> Result<Option<Uuid>, DomainError> {
    let kind: String = row
        .try_get("", "owner_type")
        .map_err(|_| DomainError::internal_error("invalid owner_type"))?;
    match kind.as_str() {
        "organization" => {
            Ok(Some(row.try_get("", "owner_id").map_err(|_| {
                DomainError::internal_error("invalid owner_id")
            })?))
        }
        "personal" => Ok(None),
        _ => Err(DomainError::internal_error("unknown owner_type")),
    }
}

/// Synchronous local parent map so steady-state cache hits perform zero SQL I/O.
#[derive(Default)]
pub struct ProjectHierarchyCache {
    projects: RwLock<HashMap<Uuid, Option<Uuid>>>,
    components: RwLock<HashMap<Uuid, (Uuid, Option<Uuid>)>>,
}

impl ProjectHierarchyCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    async fn warm_project(
        &self,
        db: &DatabaseConnection,
        project_id: Uuid,
    ) -> Result<(), DomainError> {
        if project_id.is_nil()
            || self
                .projects
                .read()
                .is_ok_and(|map| map.contains_key(&project_id))
        {
            return Ok(());
        }
        let txn =
            crate::repository::project_repository::begin_project_read_txn(db, project_id).await?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT owner_type, owner_id FROM projects WHERE id=$1",
                [project_id.into()],
            ))
            .await
            .map_err(|_| DomainError::internal_error("project hierarchy lookup failed"));
        let row = match row {
            Ok(row) => {
                txn.commit()
                    .await
                    .map_err(|_| DomainError::internal_error("project hierarchy commit failed"))?;
                row
            }
            Err(err) => {
                let _ = txn.rollback().await;
                return Err(err);
            }
        };
        if let Some(row) = row {
            let org = decode_owner_org(&row)?;
            if let Ok(mut map) = self.projects.write() {
                map.insert(project_id, org);
            }
        }
        Ok(())
    }

    async fn warm_component(
        &self,
        db: &DatabaseConnection,
        component_id: Uuid,
    ) -> Result<(), DomainError> {
        if component_id.is_nil()
            || self
                .components
                .read()
                .is_ok_and(|map| map.contains_key(&component_id))
        {
            return Ok(());
        }
        let txn = db
            .begin()
            .await
            .map_err(|_| DomainError::internal_error("component hierarchy txn failed"))?;
        if tenant_vault::set_rls_setting(
            &txn,
            "app.current_component_id",
            &component_id.to_string(),
        )
        .await
        .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "component hierarchy RLS scope failed",
            ));
        }
        let comp = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT project_id FROM project_components WHERE id=$1",
                [component_id.into()],
            ))
            .await
            .map_err(|_| DomainError::internal_error("component hierarchy lookup failed"))?;
        let Some(comp) = comp else {
            txn.commit()
                .await
                .map_err(|_| DomainError::internal_error("component hierarchy commit failed"))?;
            return Ok(());
        };
        let project_id: Uuid = comp
            .try_get("", "project_id")
            .map_err(|_| DomainError::internal_error("invalid project_id"))?;
        if tenant_vault::set_project_scope(&txn, project_id)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "component project RLS scope failed",
            ));
        }
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT owner_type, owner_id FROM projects WHERE id=$1",
                [project_id.into()],
            ))
            .await
            .map_err(|_| DomainError::internal_error("component hierarchy lookup failed"))?;
        txn.commit()
            .await
            .map_err(|_| DomainError::internal_error("component hierarchy commit failed"))?;
        if let Some(row) = row {
            let org = decode_owner_org(&row)?;
            if let Ok(mut map) = self.components.write() {
                map.insert(component_id, (project_id, org));
            }
        }
        Ok(())
    }

    /// Populate parent metadata only when a project or component is cold on this replica.
    ///
    /// # Errors
    /// Fails closed if the writer database cannot be queried.
    pub async fn warm(
        &self,
        db: &DatabaseConnection,
        resource: ResourceRef,
    ) -> Result<(), DomainError> {
        match resource.object_type {
            "project" => self.warm_project(db, resource.object_id).await,
            "component" => self.warm_component(db, resource.object_id).await,
            _ => Ok(()),
        }
    }

    fn parents(&self, resource: ResourceRef) -> Option<Vec<ResourceRef>> {
        match resource.object_type {
            "organization" => Some(Vec::new()),
            "project" => {
                let org = self
                    .projects
                    .read()
                    .ok()?
                    .get(&resource.object_id)
                    .copied()?;
                Some(
                    org.map(|id| ResourceRef::new("organization", id))
                        .into_iter()
                        .collect(),
                )
            }
            "component" => {
                let (project, org) = self
                    .components
                    .read()
                    .ok()?
                    .get(&resource.object_id)
                    .copied()?;
                let mut parents = vec![ResourceRef::new("project", project)];
                if let Some(id) = org {
                    parents.push(ResourceRef::new("organization", id));
                }
                Some(parents)
            }
            _ => None,
        }
    }
}

/// Warms cold project/component hierarchy metadata once per replica before cache lookup.
pub struct HierarchyAwareChecker {
    pub db: Arc<DatabaseConnection>,
    pub hierarchy: Arc<ProjectHierarchyCache>,
    pub inner: Arc<dyn PermissionChecker>,
}

#[async_trait]
impl PermissionChecker for HierarchyAwareChecker {
    async fn check(
        &self,
        subject: Subject,
        action: Permission,
        resource: ResourceRef,
    ) -> Result<bool, DomainError> {
        self.hierarchy.warm(&self.db, resource).await?;
        self.inner.check(subject, action, resource).await
    }
}

/// Authoritative Manifesto writer reader implementing [`PermissionAuthority`].
pub struct ManifestoAuthorizationAuthority {
    db: Arc<DatabaseConnection>,
    policy: PrincipalPolicy,
    hierarchy: Arc<ProjectHierarchyCache>,
    hive_proof: Option<Arc<dyn OrganizationProof>>,
}

impl ManifestoAuthorizationAuthority {
    #[must_use]
    pub const fn new(
        db: Arc<DatabaseConnection>,
        policy: PrincipalPolicy,
        hierarchy: Arc<ProjectHierarchyCache>,
        hive_proof: Option<Arc<dyn OrganizationProof>>,
    ) -> Self {
        Self {
            db,
            policy,
            hierarchy,
            hive_proof,
        }
    }

    fn platform_account(&self, subject: &Subject) -> Option<Uuid> {
        match &subject.kind {
            SubjectKind::Wildcard => None,
            SubjectKind::LegacyPlatform => (!subject.user_id.is_nil()).then_some(subject.user_id),
            SubjectKind::Principal(principal) => self.policy.platform_user_id(principal).ok(),
        }
    }

    fn principal_for_hive(subject: &Subject) -> Option<Principal> {
        match &subject.kind {
            SubjectKind::Principal(p) => Some(Principal {
                issuer: p.issuer.clone(),
                subject: p.subject,
            }),
            _ => None,
        }
    }

    async fn prove_org(
        &self,
        org: Uuid,
        target: Target,
        request: PermissionRequest<'_>,
    ) -> Result<OrganizationEvidence, DomainError> {
        let proof = self
            .hive_proof
            .as_ref()
            .ok_or_else(|| DomainError::internal_error("Hive organization proof unavailable"))?;
        let question = Question {
            target,
            action: request.action,
            organization: org,
            principal: Self::principal_for_hive(request.subject),
        };
        proof
            .prove(question)
            .await
            .map_err(|_| DomainError::internal_error("Hive organization proof failed"))
    }
}

fn to_scope_version(scope: PermissionScope, head: Head) -> Result<ScopeVersion, DomainError> {
    let committed = u64::try_from(head.committed)
        .map_err(|_| DomainError::internal_error("invalid committed generation"))?;
    let projected = u64::try_from(head.projected)
        .map_err(|_| DomainError::internal_error("invalid projected generation"))?;
    Ok(ScopeVersion {
        scope,
        committed,
        projected,
    })
}

fn evaluate_project(
    grants: &BTreeSet<Grant>,
    account: Option<Uuid>,
    org_level: Option<Level>,
    action: Permission,
) -> bool {
    if action == Permission::Read && grants.contains(&Grant::Public) {
        return true;
    }
    if let Some(account) = account {
        let direct = grants
            .iter()
            .filter_map(|g| match g {
                Grant::Project { account: id, level } if *id == account => Some(*level),
                _ => None,
            })
            .max();
        if direct.is_some_and(|level| level.satisfies(action)) {
            return true;
        }
    }
    if let Some(level) = org_level {
        if action != Permission::Owner
            && level.satisfies(Permission::Admin)
            && grants
                .iter()
                .any(|g| matches!(g, Grant::OrganizationParent(_)))
        {
            return true;
        }
        if action == Permission::Read
            && level.satisfies(Permission::Read)
            && grants
                .iter()
                .any(|g| matches!(g, Grant::OrganizationViewers(_)))
        {
            return true;
        }
    }
    false
}

fn evaluate_component(
    component_id: Uuid,
    grants: &BTreeSet<Grant>,
    account: Option<Uuid>,
    org_level: Option<Level>,
    action: Permission,
) -> bool {
    if !grants.contains(&Grant::ComponentParent(component_id)) {
        return false;
    }
    if matches!(action, Permission::Owner | Permission::Admin) {
        return evaluate_project(grants, account, org_level, action);
    }
    if evaluate_project(grants, account, org_level, Permission::Admin) {
        return true;
    }
    let Some(account) = account else {
        return false;
    };
    grants.iter().any(|g| match g {
        Grant::Component {
            account: id,
            component,
            edit,
        } if *id == account && (component.is_none() || *component == Some(component_id)) => {
            match action {
                Permission::Write => *edit,
                Permission::Read => true,
                _ => false,
            }
        }
        _ => false,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProjectScopeAudience {
    NonProject,
    NonPlatform,
    Audience(Audience),
}

fn project_audience(
    scope: &PermissionScope,
    project: Uuid,
    policy: &PrincipalPolicy,
) -> ProjectScopeAudience {
    match scope {
        PermissionScope::Resource(r) if r.object_type == "project" && r.object_id == project => {
            ProjectScopeAudience::Audience(Audience::All)
        }
        PermissionScope::LegacyPlatform { resource, user_id }
            if resource.object_type == "project" && resource.object_id == project =>
        {
            ProjectScopeAudience::Audience(Audience::Account(*user_id))
        }
        PermissionScope::Principal {
            resource,
            principal,
        } if resource.object_type == "project" && resource.object_id == project => policy
            .platform_user_id(principal)
            .ok()
            .map_or(ProjectScopeAudience::NonPlatform, |id| {
                ProjectScopeAudience::Audience(Audience::Account(id))
            }),
        _ => ProjectScopeAudience::NonProject,
    }
}

fn org_head_for_scope(scope: &PermissionScope, ev: &OrganizationEvidence) -> Option<Head> {
    match scope {
        PermissionScope::Resource(r)
            if r.object_type == "organization" && r.object_id == ev.question.organization =>
        {
            Some(ev.resource)
        }
        PermissionScope::Principal { resource, .. }
            if resource.object_type == "organization"
                && resource.object_id == ev.question.organization =>
        {
            ev.principal
        }
        _ => None,
    }
}

impl ManifestoAuthorizationAuthority {
    async fn revalidate_organization(
        &self,
        request: PermissionRequest<'_>,
        required: &[ScopeVersion],
    ) -> Result<PermissionProof, DomainError> {
        let org = request.resource.object_id;
        let ev = self
            .prove_org(org, Target::Organization(org), request)
            .await?;
        let mut versions = Vec::with_capacity(required.len());
        for floor in required {
            let head = org_head_for_scope(&floor.scope, &ev)
                .ok_or_else(|| DomainError::permission_denied("unexpected org scope"))?;
            versions.push(to_scope_version(floor.scope.clone(), head)?);
        }
        let allowed = ev
            .level
            .is_some_and(|level| level.satisfies(request.action));
        Ok(PermissionProof::new(
            request,
            RevalidatedDecision::Authoritative(allowed),
            versions,
        ))
    }

    fn resolve_target(
        &self,
        resource: ResourceRef,
    ) -> Result<(Uuid, Option<Uuid>, Target), DomainError> {
        match resource.object_type {
            "project" => Ok((
                resource.object_id,
                None,
                Target::Project(resource.object_id),
            )),
            "component" => {
                let (pid, _) = self
                    .hierarchy
                    .components
                    .read()
                    .ok()
                    .and_then(|map| map.get(&resource.object_id).copied())
                    .ok_or_else(|| DomainError::permission_denied("unknown component"))?;
                Ok((
                    pid,
                    Some(resource.object_id),
                    Target::Component(resource.object_id),
                ))
            }
            _ => Err(DomainError::permission_denied("unsupported resource")),
        }
    }
}

fn assemble_versions(
    required: &[ScopeVersion],
    project_heads: &[(usize, Head)],
    org_ev: Option<&OrganizationEvidence>,
) -> Result<Vec<ScopeVersion>, DomainError> {
    let mut versions = Vec::with_capacity(required.len());
    for (idx, floor) in required.iter().enumerate() {
        let head = if let Some((_, h)) = project_heads.iter().find(|(i, _)| *i == idx) {
            *h
        } else if let Some(ev) = org_ev {
            org_head_for_scope(&floor.scope, ev)
                .ok_or_else(|| DomainError::permission_denied("unexpected org scope"))?
        } else if matches!(
            &floor.scope,
            PermissionScope::Resource(r)
                | PermissionScope::Principal { resource: r, .. }
                | PermissionScope::LegacyPlatform { resource: r, .. }
                if r.object_type == "component"
        ) {
            Head::default()
        } else {
            return Err(DomainError::permission_denied("unexpected scope"));
        };
        versions.push(to_scope_version(floor.scope.clone(), head)?);
    }
    Ok(versions)
}

#[async_trait]
impl PermissionAuthority for ManifestoAuthorizationAuthority {
    fn dependencies(&self, request: PermissionRequest<'_>) -> Option<Vec<ResourceRef>> {
        self.hierarchy.parents(request.resource)
    }

    async fn revalidate(
        &self,
        request: PermissionRequest<'_>,
        required: &[ScopeVersion],
        _connected: bool,
    ) -> Result<PermissionProof, DomainError> {
        if request.resource.object_type == "organization" {
            return self.revalidate_organization(request, required).await;
        }
        let (project_id, component_id, target) = self.resolve_target(request.resource)?;
        let txn = writer::snapshot(&self.db)
            .await
            .map_err(|_| DomainError::internal_error("authorization snapshot unavailable"))?;
        if tenant_vault::set_project_scope(&txn, project_id)
            .await
            .is_err()
        {
            let _ = txn.rollback().await;
            return Err(DomainError::internal_error(
                "authorization project RLS scope unavailable",
            ));
        }
        let header = Header::read(&txn, project_id)
            .await
            .map_err(|_| DomainError::internal_error("project header unavailable"))?;
        let effective = grants(&txn, project_id, header.as_ref(), Focus::All)
            .await
            .map_err(|_| DomainError::internal_error("project grants unavailable"))?;
        let mut project_heads = Vec::new();
        for (idx, floor) in required.iter().enumerate() {
            match project_audience(&floor.scope, project_id, &self.policy) {
                ProjectScopeAudience::Audience(aud) => {
                    let head = writer::versions(&txn, Root::Project(project_id), &aud)
                        .await
                        .map_err(|_| DomainError::internal_error("project versions unavailable"))?
                        .1;
                    project_heads.push((idx, head));
                }
                ProjectScopeAudience::NonPlatform => project_heads.push((idx, Head::default())),
                ProjectScopeAudience::NonProject => {}
            }
        }
        txn.commit()
            .await
            .map_err(|_| DomainError::internal_error("snapshot commit failed"))?;
        let org_ev = if let Some(org) = header.as_ref().and_then(|h| h.organization) {
            Some(self.prove_org(org, target, request).await?)
        } else {
            None
        };
        let versions = assemble_versions(required, &project_heads, org_ev.as_ref())?;
        let account = self.platform_account(request.subject);
        let org_level = org_ev.as_ref().and_then(|ev| ev.level);
        let allowed = component_id.map_or_else(
            || evaluate_project(&effective, account, org_level, request.action),
            |cid| evaluate_component(cid, &effective, account, org_level, request.action),
        );
        Ok(PermissionProof::new(
            request,
            RevalidatedDecision::Authoritative(allowed),
            versions,
        ))
    }
}
