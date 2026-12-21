//! Collect effective authorization edges while the project row is locked.
//! Request payloads and pre-transaction event snapshots are not evidence.
use authorization_journal::{writer, Audience, Delta, Error, Grant, Level, Root};
use manifesto_application::ApplicationError;
use manifesto_events::exact_user_tuple;
use rustycog::{events::DomainEvent, outbox::OutboxRecorder};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use std::collections::BTreeSet;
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
