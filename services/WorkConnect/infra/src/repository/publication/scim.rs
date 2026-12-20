//! SCIM preconditions and idempotency share the existing publication lock.

use super::{counter, locked, resources, step_with_view, Store};
use sqlx::PgConnection;
use uuid::Uuid;
use work_connect_domain::{
    port::repository::Committed,
    provisioning::{
        scim::{Collection, Edit, Kind, Problem, Reply, Request, Write},
        Authority, Binding, Delta, DirectoryRevision, Envelope, Facts, Input, Outcome, Position,
        Reason, SourceKind,
    },
};

const fn problem(reason: Reason) -> Problem {
    match reason {
        Reason::Denied | Reason::Stale => Problem::Denied,
        Reason::Conflict => Problem::Conflict,
        Reason::Invalid(_) | Reason::Incomplete(_) => Problem::Invalid,
        Reason::Unavailable => Problem::Unavailable,
    }
}

fn unavailable<T>(_: T) -> Problem {
    Problem::Unavailable
}

pub(in crate::repository) async fn execute(
    store: &Store,
    authority: Authority,
    request: &Request,
) -> Result<Reply, Problem> {
    let Authority::Workload(binding) = authority else {
        return Err(Problem::Denied);
    };
    if binding.kind != SourceKind::Scim || !binding.enabled {
        return Err(Problem::Denied);
    }
    let mut tx = store.0.begin().await.map_err(unavailable)?;
    let mut facts = locked(&mut tx, authority, binding, None)
        .await
        .map_err(problem)?;
    if facts.head.needs_cut || !facts.pending.is_empty() {
        return Err(Problem::Conflict);
    }
    resources::read_view(&mut tx, &mut facts)
        .await
        .map_err(problem)?;
    let reply = match request {
        Request::Read(kind, id) => current(&facts, *kind, *id, false)?,
        Request::Write(operation, write) => write_once(&mut tx, facts, *operation, write).await?,
    };
    tx.commit().await.map_err(unavailable)?;
    Ok(reply)
}

fn current(facts: &Facts, kind: Kind, id: Uuid, replay: bool) -> Result<Reply, Problem> {
    let collection = Collection::new(&facts.directory, facts.head.binding.scope);
    let record = match collection.get(kind, id) {
        Ok(record) => Some(record),
        Err(Problem::Missing) if replay => None,
        Err(error) => return Err(error),
    };
    Ok(Reply {
        id,
        revision: facts.head.revision,
        record,
        created: false,
    })
}

async fn replay(
    db: &mut PgConnection,
    binding: Binding,
    operation: Uuid,
    fingerprint: &str,
) -> Result<Option<Uuid>, Problem> {
    let row: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT request_hash, resource_id FROM work_connect_scim_requests
         WHERE organization_id=$1 AND population_id=$2 AND epoch=$3 AND operation=$4",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0).map_err(problem)?)
    .bind(operation)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?;
    match row {
        Some((hash, id)) if hash == fingerprint => Ok(Some(id)),
        Some(_) => Err(Problem::Conflict),
        None => Ok(None),
    }
}

async fn new_id(db: &mut PgConnection) -> Result<Uuid, Problem> {
    let id = Uuid::new_v4();
    let reserved: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM work_connect_scim_owners WHERE scim_id=$1)
             OR EXISTS(SELECT 1 FROM work_connect_resources WHERE scim_id=$1)",
    )
    .bind(id.to_string())
    .fetch_one(db)
    .await
    .map_err(unavailable)?;
    if reserved {
        return Err(Problem::Conflict);
    }
    Ok(id)
}

async fn write_once(
    db: &mut PgConnection,
    facts: Facts,
    operation: Uuid,
    write: &Write,
) -> Result<Reply, Problem> {
    if operation.is_nil() {
        return Err(Problem::Invalid);
    }
    let head = facts.head;
    let binding = head.binding;
    let fingerprint = write.fingerprint()?;
    if let Some(id) = replay(db, binding, operation, &fingerprint).await? {
        return current(&facts, write.kind(), id, true);
    }
    let view = Collection::new(&facts.directory, binding.scope);
    let (id, changes) = match write {
        Write::Create(record) => {
            let id = new_id(db).await?;
            (id, view.create(id, record)?)
        }
        Write::Modify {
            kind,
            id,
            expected,
            edit,
        } => {
            if *expected != head.revision {
                return Err(Problem::Stale);
            }
            (*id, view.edit(*kind, *id, edit)?)
        }
    };
    let position = Position(head.cursor.0.checked_add(1).ok_or(Problem::Unavailable)?);
    let input = Input::Delta(Delta {
        envelope: Envelope {
            binding,
            operation,
            position,
        },
        predecessor: Some(head.cursor),
        changes,
    });
    let Committed::Source(receipt) = step_with_view(db, facts, &input, None)
        .await
        .map_err(problem)?
    else {
        return Err(Problem::Unavailable);
    };
    let Outcome::Published(report) = receipt.outcome else {
        return Err(Problem::Conflict);
    };
    if report.revision
        != DirectoryRevision(head.revision.0.checked_add(1).ok_or(Problem::Unavailable)?)
    {
        return Err(Problem::Conflict);
    }
    sqlx::query(
        "INSERT INTO work_connect_scim_requests
         (organization_id, population_id, epoch, operation, request_hash, resource_id)
         VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0).map_err(problem)?)
    .bind(operation)
    .bind(fingerprint)
    .bind(id)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    let mut next = Facts::new(head, Authority::Workload(binding));
    next.head.revision = report.revision;
    resources::read_view(db, &mut next).await.map_err(problem)?;
    let deleted = matches!(
        write,
        Write::Modify {
            edit: Edit::Delete,
            ..
        }
    );
    let mut reply = current(&next, write.kind(), id, deleted)?;
    if deleted != reply.record.is_none() {
        return Err(Problem::Unavailable);
    }
    reply.created = matches!(write, Write::Create(_));
    Ok(reply)
}
