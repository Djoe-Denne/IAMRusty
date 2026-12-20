//! A private Hive permit has exactly one durable outcome: retired or consumed.
//! The organization lock also serializes SCIM, pulls and every review decision.
use super::{claims::counter, enrollment, publication, unavailable, Source, Store};
use crate::SealedExport;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;
use work_connect_domain::provisioning::{
    administration::{Action, Preview, Proposal, Reply, Reviewer},
    Activity, Admin, AdminPrincipal, Authority, Control, Cut, Facts, Input, Order, Outcome,
    PersonKey, Reason, Receipt, Recovery, Review, Snapshot, Withdrawal,
};

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Target {
    Empty(Uuid),
    Recovery(Uuid),
}

pub(super) async fn execute(
    store: &Store,
    source: &Source,
    action: &Action,
) -> Result<Reply, Reason> {
    // Read the operator mount before taking any database locks. Even a failed
    // mount must not prevent retirement of an uncertain delivery.
    let binding = source.binding;
    let manifest = match (&source.reader, action) {
        (
            Some(reader),
            Action::Review {
                proposal: Proposal::Empty,
                ..
            }
            | Action::Approve { .. },
        ) => Some(reader.manifest(binding).await?),
        _ => None,
    };
    let mut tx = store.0.begin().await.map_err(unavailable)?;
    let mut facts = publication::lock_pull(&mut tx, Authority::Workload(binding), binding).await?;
    let mut reply = source.reply();
    reply.enrollment = Some(enrollment(&mut tx, source).await?.0);
    reply.cursor = facts.head.cursor.0;
    reply.revision = facts.head.revision.0;
    let org = binding.scope.organization;
    if let Action::Retire { permit } = action {
        reply.permit = Some(*permit);
        reply.applied = retire(&mut tx, org, *permit).await?;
    } else {
        if facts.head.needs_cut || !facts.pending.is_empty() || reply.revision == 0 {
            return Err(Reason::Conflict);
        }
        publication::read_view(&mut tx, &mut facts).await?;
        match action {
            Action::Review { reviewer, proposal } => {
                let admin = verify(&mut tx, &facts, reviewer).await?;
                let target = match proposal {
                    Proposal::Empty => {
                        Target::Empty(manifest.as_ref().ok_or(Reason::Denied)?.export_id)
                    }
                    Proposal::Recovery { person } => Target::Recovery(*person),
                };
                let control = Control {
                    id: Uuid::new_v4(),
                    admin,
                };
                let (_, affected) =
                    resolve(&mut tx, &facts, control, target, manifest.as_ref()).await?;
                reply.preview = Some(prepare(&mut tx, control, target, affected).await?);
            }
            Action::Approve {
                reviewer,
                review_id,
                permit,
            } => {
                let admin = verify(&mut tx, &facts, reviewer).await?;
                let control = Control {
                    id: *review_id,
                    admin,
                };
                let applied = consume(&mut tx, facts, control, *permit, manifest.as_ref()).await?;
                reply.permit = Some(*permit);
                reply.applied = Some(applied);
                reply.revision = applied;
            }
            _ => return Err(Reason::Denied),
        }
    }
    tx.commit().await.map_err(unavailable)?;
    Ok(reply)
}

async fn verify(
    db: &mut PgConnection,
    facts: &Facts,
    reviewer: &Reviewer,
) -> Result<Admin, Reason> {
    let issuer = reviewer.issuer.as_str();
    let scope = facts.head.binding.scope;
    if issuer.trim() != issuer || issuer.len() > 256 {
        return Err(Reason::Denied);
    }
    if let Some(person) = reviewer.person {
        let current: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_connect_resources WHERE organization_id=$1
             AND population_id=$2 AND source_id=$3 AND resource_id=$4 AND is_person AND block IS NULL)",
        )
        .bind(scope.organization).bind(scope.population).bind(scope.source).bind(person)
        .fetch_one(db).await.map_err(unavailable)?;
        if !current {
            return Err(Reason::Denied);
        }
    }
    Ok(Admin {
        organization: scope.organization,
        principal: AdminPrincipal::from_verified(issuer, reviewer.subject).ok_or(Reason::Denied)?,
        fence: facts.head.revision.0,
    })
}

async fn prepare(
    db: &mut PgConnection,
    control: Control,
    target: Target,
    affected: u64,
) -> Result<Preview, Reason> {
    let admin = control.admin;
    sqlx::query(
        "DELETE FROM work_connect_admin_reviews
        WHERE organization_id=$1 AND reviewer=$2 AND applied IS NULL",
    )
    .bind(admin.organization)
    .bind(admin.principal.as_bytes())
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    sqlx::query(
        "INSERT INTO work_connect_admin_reviews
        (organization_id,id,reviewer,revision,target) VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(admin.organization)
    .bind(control.id)
    .bind(admin.principal.as_bytes())
    .bind(counter(admin.fence)?)
    .bind(serde_json::to_string(&target).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(Preview {
        id: control.id,
        revision: admin.fence,
        affected,
    })
}

async fn consume(
    db: &mut PgConnection,
    facts: Facts,
    control: Control,
    permit: Uuid,
    manifest: Option<&SealedExport>,
) -> Result<u64, Reason> {
    if permit.is_nil() || control.id.is_nil() {
        return Err(Reason::Denied);
    }
    let admin = control.admin;
    let row: (String, Option<i64>) = sqlx::query_as(
        "SELECT target,applied FROM work_connect_admin_reviews
         WHERE organization_id=$1 AND id=$2 AND reviewer=$3
           AND (applied IS NOT NULL OR (revision=$4 AND expires_at>clock_timestamp()))",
    )
    .bind(admin.organization)
    .bind(control.id)
    .bind(admin.principal.as_bytes())
    .bind(counter(admin.fence)?)
    .fetch_optional(&mut *db)
    .await
    .map_err(unavailable)?
    .ok_or(Reason::Conflict)?;
    if let Some(applied) = row.1 {
        // A replay acknowledges the historical publication only. Do not
        // lift a newer withdrawal or replace a newer directory.
        let original: Option<Uuid> = sqlx::query_scalar(
            "SELECT review_id FROM work_connect_admin_permits WHERE organization_id=$1 AND permit=$2",
        )
        .bind(admin.organization).bind(permit).fetch_optional(db).await
        .map_err(unavailable)?.flatten();
        if original != Some(control.id) {
            return Err(Reason::Conflict);
        }
        return u64::try_from(applied).map_err(unavailable);
    }
    let target: Target = serde_json::from_str(&row.0).map_err(unavailable)?;
    let (input, _) = resolve(db, &facts, control, target, manifest).await?;
    publication::consume_permit(db, facts, &input, permit).await
}

async fn retire(db: &mut PgConnection, org: Uuid, permit: Uuid) -> Result<Option<u64>, Reason> {
    if permit.is_nil() {
        return Err(Reason::Denied);
    }
    sqlx::query(
        "INSERT INTO work_connect_admin_permits (organization_id,permit)
         VALUES ($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(org)
    .bind(permit)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    let row: (Option<Uuid>, Option<i64>) = sqlx::query_as(
        "SELECT p.review_id,r.applied FROM work_connect_admin_permits p
         LEFT JOIN work_connect_admin_reviews r ON r.organization_id=p.organization_id AND r.id=p.review_id
         WHERE p.organization_id=$1 AND p.permit=$2",
    )
    .bind(org).bind(permit).fetch_one(db).await.map_err(unavailable)?;
    match row {
        (None, None) => Ok(None),
        (Some(_), Some(n)) => Ok(Some(u64::try_from(n).map_err(unavailable)?)),
        _ => Err(Reason::Unavailable),
    }
}

async fn resolve(
    db: &mut PgConnection,
    facts: &Facts,
    control: Control,
    target: Target,
    manifest: Option<&SealedExport>,
) -> Result<(Input, u64), Reason> {
    match target {
        Target::Empty(run) => {
            let current = manifest
                .filter(|m| m.export_id == run)
                .ok_or(Reason::Conflict)?;
            let input = empty(db, facts, control, current).await?;
            Ok((
                input,
                u64::try_from(facts.directory.people.len()).map_err(unavailable)?,
            ))
        }
        Target::Recovery(person) => {
            let proof = recovery(db, facts, person).await?;
            Ok((Input::ApproveRecovery(control, proof), 1))
        }
    }
}

async fn recovery(db: &mut PgConnection, facts: &Facts, id: Uuid) -> Result<Recovery, Reason> {
    let binding = facts.head.binding;
    let scope = binding.scope;
    let (key, block): (String, String) = sqlx::query_as(
        "SELECT stable_key,block FROM work_connect_resources WHERE organization_id=$1
         AND population_id=$2 AND source_id=$3 AND resource_id=$4 AND is_person AND block IS NOT NULL",
    )
    .bind(scope.organization).bind(scope.population).bind(scope.source).bind(id)
    .fetch_optional(db).await.map_err(unavailable)?.ok_or(Reason::Conflict)?;
    let person = PersonKey(scope, serde_json::from_str(&key).map_err(unavailable)?);
    let withdrawal: Withdrawal = serde_json::from_str(&block).map_err(unavailable)?;
    let Activity::Active(active) = facts
        .directory
        .people
        .get(&person)
        .ok_or(Reason::Conflict)?
        .activity
    else {
        return Err(Reason::Conflict);
    };
    if active.binding != binding
        || withdrawal.observed.binding != binding
        || active.position <= withdrawal.observed.position
        || active.position > facts.head.cursor
    {
        return Err(Reason::Conflict);
    }
    Ok(Recovery {
        person,
        withdrawal: withdrawal.revision,
        active,
    })
}

async fn empty(
    db: &mut PgConnection,
    facts: &Facts,
    control: Control,
    manifest: &SealedExport,
) -> Result<Input, Reason> {
    let binding = facts.head.binding;
    let run = manifest.export_id;
    let (receipt, snapshot): (String, String) = sqlx::query_as(
        "SELECT r.receipt,s.snapshot FROM work_connect_snapshot_reviews r
         JOIN work_connect_stages s USING (organization_id,population_id,epoch)
         JOIN work_connect_openldap_runs x USING (organization_id,population_id,epoch)
         WHERE r.organization_id=$1 AND r.population_id=$2 AND r.epoch=$3 AND r.candidate=$4
         AND x.run=r.candidate AND s.run=x.run AND s.complete AND x.projection=$5
         AND r.source_position=$6 AND r.reviewed_revision=$7",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(run)
    .bind(manifest.projection.as_slice())
    .bind(counter(manifest.position.0)?)
    .bind(counter(facts.head.revision.0)?)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .ok_or(Reason::Conflict)?;
    let receipt: Receipt = serde_json::from_str(&receipt).map_err(unavailable)?;
    let snapshot: Snapshot = serde_json::from_str(&snapshot).map_err(unavailable)?;
    let base = facts.head.cursor;
    let revision = facts.head.revision;
    if facts.directory.people.is_empty()
        || !snapshot.people.is_empty()
        || receipt.outcome != Outcome::PendingReview(revision)
        || receipt.envelope.binding != binding
        || receipt.envelope.position != manifest.position
        || receipt.order != Order::Snapshot(run, base)
    {
        return Err(Reason::Conflict);
    }
    let cut = Cut {
        run,
        base,
        envelope: receipt.envelope,
        snapshot,
    };
    Ok(Input::ConfirmCut(
        control,
        Review {
            digest: receipt.digest,
            revision,
        },
        cut,
    ))
}
