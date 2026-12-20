//! One locked reducer step per transaction. No network calls or automatic gap skipping.

mod receipts;
mod resources;
mod reviews;
pub(super) mod scim;
mod staging;

use crate::directory::VerifiedOpenLdapCut;
use sqlx::PgConnection;
use work_connect_domain::{
    port::repository::Committed,
    provisioning::{
        admit, decide, Authority, Binding, Control, Coverage, Cut, Decision, Envelope, Facts,
        Input, Order, Outcome, Position, Publication, Reason, Receipt, SourceKind, MAX_CHANGES,
    },
};

use super::{
    claims::{counter, lock_head, read_counter, unavailable},
    outbox, Store,
};

type Action = (Control, &'static str);

pub(super) async fn lock_pull(
    db: &mut PgConnection,
    authority: Authority,
    binding: Binding,
) -> Result<Facts, Reason> {
    locked(db, authority, binding, None).await
}

pub(super) async fn read_view(db: &mut PgConnection, facts: &mut Facts) -> Result<(), Reason> {
    resources::read_view(db, facts).await
}

// Only the enrolled Hive capability may reach this entry point. The caller
// holds the organization and publication locks and has checked the exact
// reviewer, unfinished permit, binding and approved generation in this transaction.
pub(super) async fn consume_permit(
    db: &mut PgConnection,
    mut facts: Facts,
    input: &Input,
    permit: uuid::Uuid,
) -> Result<u64, Reason> {
    let (control, action) = match input {
        Input::ConfirmCut(control, ..) => (*control, "confirm"),
        Input::ApproveRecovery(control, _) => (*control, "recover"),
        _ => return Err(Reason::Denied),
    };
    let result = sqlx::query(
        "INSERT INTO work_connect_admin_permits (organization_id,permit,review_id)
         SELECT organization_id,$2,id FROM work_connect_admin_reviews
         WHERE organization_id=$1 AND id=$3 AND reviewer=$4 AND revision=$5
           AND applied IS NULL AND expires_at>clock_timestamp()
         ON CONFLICT DO NOTHING",
    )
    .bind(control.admin.organization)
    .bind(permit)
    .bind(control.id)
    .bind(control.admin.principal.as_bytes())
    .bind(counter(facts.head.revision.0)?)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Reason::Conflict);
    }
    facts.authority = Authority::Administrator(control.admin);
    let expected = facts
        .head
        .revision
        .0
        .checked_add(1)
        .ok_or(Reason::Unavailable)?;
    let Committed::Control(report) =
        step_with_view(db, facts, input, Some((control, action))).await?
    else {
        return Err(Reason::Unavailable);
    };
    if report.revision.0 != expected {
        return Err(Reason::Conflict);
    }
    let result = sqlx::query(
        "UPDATE work_connect_admin_reviews SET applied=$3 WHERE organization_id=$1 AND id=$2
         AND applied IS NULL AND expires_at>clock_timestamp()",
    )
    .bind(control.admin.organization)
    .bind(control.id)
    .bind(counter(expected)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Reason::Stale);
    }
    Ok(expected)
}

pub(super) async fn accept_pull(
    db: &mut PgConnection,
    facts: Facts,
    verified: VerifiedOpenLdapCut,
) -> Result<Receipt, Reason> {
    let cut = verified.into_cut();
    staging::retain(db, &facts, &cut, Coverage::Complete).await?;
    // Keep the publication future out of each enclosing LDAP operation.
    let Committed::Source(receipt) =
        Box::pin(step(db, facts, &Input::FinishCut(cut), None)).await?
    else {
        return Err(Reason::Unavailable);
    };
    Ok(receipt)
}

pub(super) async fn pull_review(
    db: &mut PgConnection,
    facts: &mut Facts,
    envelope: Envelope,
    base: Position,
) -> Result<Outcome, Reason> {
    reviews::lookup(db, facts, envelope, false).await?;
    let receipt = facts.lookup.review_operation.ok_or(Reason::Unavailable)?;
    if receipt.envelope != envelope || receipt.order != Order::Snapshot(envelope.operation, base) {
        return Err(Reason::Unavailable);
    }
    Ok(receipt.outcome)
}

async fn locked(
    db: &mut PgConnection,
    authority: Authority,
    binding: Binding,
    action: Option<Action>,
) -> Result<Facts, Reason> {
    let organization = match authority {
        Authority::Workload(source) => source.scope.organization,
        Authority::Administrator(admin) => admin.organization,
        Authority::Denied => return Err(Reason::Denied),
    };
    if binding.scope.organization != organization {
        return Err(Reason::Denied);
    }
    // Same lock order as claim. Read the joined binding only after any cutover commits.
    sqlx::query(
        "SELECT organization_id FROM work_connect_provisioning_organizations
                 WHERE organization_id = $1 FOR UPDATE",
    )
    .bind(organization)
    .fetch_optional(&mut *db)
    .await
    .map_err(unavailable)?
    .ok_or(Reason::Denied)?;
    let (head, pending) = lock_head(db, organization).await?.ok_or(Reason::Denied)?;
    let mut facts = Facts::new(head, authority);
    admit(&facts, binding, action.map(|(control, _)| control))?;
    if let Some((control, kind)) = action {
        let fence: Option<i64> = sqlx::query_scalar(
            "SELECT fence FROM work_connect_control_authority
             WHERE organization_id = $1 AND principal = $2 AND action = $3 FOR SHARE",
        )
        .bind(organization)
        .bind(control.admin.principal.as_bytes())
        .bind(kind)
        .fetch_optional(&mut *db)
        .await
        .map_err(unavailable)?;
        if fence.and_then(|n| u64::try_from(n).ok()) != Some(control.admin.fence) {
            return Err(Reason::Denied);
        }
    }
    receipts::pending(db, &mut facts).await?;
    if pending == facts.pending.is_empty() {
        return Err(Reason::Unavailable);
    }
    Ok(facts)
}

pub(super) async fn stage(
    store: &Store,
    authority: Authority,
    cut: &Cut,
    coverage: Coverage,
) -> Result<(), Reason> {
    if cut.envelope.binding.kind != SourceKind::Scim {
        return Err(Reason::Denied);
    }
    let mut tx = store.0.begin().await.map_err(unavailable)?;
    let facts = locked(&mut tx, authority, cut.envelope.binding, None).await?;
    staging::retain(&mut tx, &facts, cut, coverage).await?;
    tx.commit().await.map_err(unavailable)
}

pub(super) async fn apply(
    store: &Store,
    authority: Authority,
    input: &Input,
) -> Result<Committed, Reason> {
    let (binding, action) = match input {
        Input::Delta(delta) if delta.envelope.binding.kind == SourceKind::Scim => {
            (delta.envelope.binding, None)
        }
        Input::FinishCut(cut) if cut.envelope.binding.kind == SourceKind::Scim => {
            (cut.envelope.binding, None)
        }
        Input::ConfirmCut(control, _, cut) => (cut.envelope.binding, Some((*control, "confirm"))),
        Input::ApproveRecovery(control, proof) => {
            (proof.active.binding, Some((*control, "recover")))
        }
        Input::Delta(_) | Input::FinishCut(_) | Input::Drain(_) => return Err(Reason::Denied),
    };
    let mut tx = store.0.begin().await.map_err(unavailable)?;
    let facts = locked(&mut tx, authority, binding, action).await?;
    let result = step(&mut tx, facts, input, action).await?;
    tx.commit().await.map_err(unavailable)?;
    Ok(result)
}

pub(super) async fn drain_next(
    store: &Store,
    authority: Authority,
) -> Result<Option<Receipt>, Reason> {
    let Authority::Workload(binding) = authority else {
        return Err(Reason::Denied);
    };
    if binding.kind != SourceKind::Scim {
        return Err(Reason::Denied);
    }
    let mut tx = store.0.begin().await.map_err(unavailable)?;
    let facts = locked(&mut tx, authority, binding, None).await?;
    let Some(delta) = receipts::successor(&mut tx, &facts).await? else {
        tx.commit().await.map_err(unavailable)?;
        return Ok(None);
    };
    let result = step(&mut tx, facts, &Input::Drain(delta), None).await?;
    let Committed::Source(receipt) = result else {
        return Err(Reason::Unavailable);
    };
    tx.commit().await.map_err(unavailable)?;
    Ok(Some(receipt))
}

async fn step(
    db: &mut PgConnection,
    mut facts: Facts,
    input: &Input,
    action: Option<Action>,
) -> Result<Committed, Reason> {
    resources::read_view(db, &mut facts).await?;
    step_with_view(db, facts, input, action).await
}

// The caller loaded this exact revision under the publication lock.
// An empty directory is also a complete view.
async fn step_with_view(
    db: &mut PgConnection,
    mut facts: Facts,
    input: &Input,
    action: Option<Action>,
) -> Result<Committed, Reason> {
    match input {
        Input::Delta(delta) | Input::Drain(delta) => {
            if delta.changes.len() > MAX_CHANGES {
                return Err(Reason::Unavailable);
            }
            receipts::lookup(db, &mut facts, delta.envelope).await?;
            reviews::lookup(db, &mut facts, delta.envelope, false).await?;
        }
        Input::FinishCut(cut) | Input::ConfirmCut(_, _, cut) => {
            receipts::lookup(db, &mut facts, cut.envelope).await?;
            reviews::lookup(db, &mut facts, cut.envelope, true).await?;
            facts.stage = staging::verified(db, cut).await?;
        }
        Input::ApproveRecovery(_, proof) => {
            if proof.person.0 != facts.head.binding.scope {
                return Err(Reason::Denied);
            }
        }
    }
    if let Some(action) = action {
        receipts::control(db, &mut facts, action).await?;
    }
    let keys = resources::load_resources(db, &mut facts, input).await?;
    match decide(&facts, input) {
        Decision::Rejected(reason) => Err(reason),
        Decision::ControlReplay(report) => Ok(Committed::Control(report)),
        Decision::Replay { receipt, alias } => {
            if matches!(
                receipt.outcome,
                Outcome::PendingReview(_) | Outcome::Superseded
            ) {
                reviews::alias(db, &receipt, alias).await?;
            } else {
                receipts::alias(db, &receipt, alias).await?;
            }
            Ok(Committed::Source(receipt))
        }
        Decision::Hold(receipt) => {
            keys.reserve(db, facts.head.binding.scope).await?;
            if matches!(receipt.outcome, Outcome::PendingReview(_)) {
                reviews::hold(db, &receipt).await?;
                return Ok(Committed::Source(receipt));
            }
            receipts::store(db, &receipt, Some(input)).await?;
            if matches!(input, Input::Delta(_)) {
                sqlx::query(
                    "UPDATE work_connect_provisioning_heads SET pending_gap = true
                             WHERE organization_id = $1 AND population_id = $2 AND epoch = $3",
                )
                .bind(facts.head.binding.scope.organization)
                .bind(facts.head.binding.scope.population)
                .bind(counter(facts.head.binding.epoch.0)?)
                .execute(db)
                .await
                .map_err(unavailable)?;
            }
            Ok(Committed::Source(receipt))
        }
        Decision::Publish(plan) => {
            resources::persist(db, &plan, keys).await?;
            if let Some(receipt) = &plan.source {
                receipts::store(db, receipt, None).await?;
                if matches!(input, Input::ConfirmCut(..)) {
                    reviews::publish(db, receipt).await?;
                }
            }
            let result = if let Some(control) = &plan.control {
                receipts::save_control(db, &plan.next.binding, control, input).await?;
                Committed::Control(plan.report)
            } else {
                Committed::Source(plan.source.ok_or(Reason::Unavailable)?)
            };
            publish(db, &plan).await?;
            Ok(result)
        }
    }
}

async fn publish(db: &mut PgConnection, plan: &Publication) -> Result<(), Reason> {
    let (scope, revision) = plan.intent();
    let epoch = counter(plan.next.binding.epoch.0)?;
    let updated = sqlx::query(
        "UPDATE work_connect_provisioning_heads SET source_cursor = $4, directory_revision = $5,
            needs_cut = $6, pending_gap = EXISTS (
              SELECT 1 FROM work_connect_receipts WHERE organization_id = $1
              AND population_id = $2 AND epoch = $3 AND predecessor IS NOT NULL)
         WHERE organization_id = $1 AND population_id = $2 AND epoch = $3
           AND source_cursor = $7 AND directory_revision = $8",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(epoch)
    .bind(counter(plan.next.cursor.0)?)
    .bind(counter(revision.0)?)
    .bind(plan.next.needs_cut)
    .bind(counter(plan.expected.cursor.0)?)
    .bind(counter(plan.expected.revision.0)?)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    if updated.rows_affected() != 1 {
        return Err(Reason::Stale);
    }
    let withdrawals: Vec<_> = plan.withdrawals.iter().collect();
    sqlx::query(
        "INSERT INTO work_connect_publication_intents
         (organization_id, population_id, epoch, revision, source_cursor, report, withdrawals, lifted_key)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(scope.organization).bind(scope.population).bind(epoch)
    .bind(counter(revision.0)?).bind(counter(plan.next.cursor.0)?)
    .bind(serde_json::to_string(&plan.report).map_err(unavailable)?)
    .bind(serde_json::to_string(&withdrawals).map_err(unavailable)?)
    .bind(plan.lift.as_ref().map(serde_json::to_string).transpose().map_err(unavailable)?)
    .execute(&mut *db).await.map_err(unavailable)?;
    outbox::record(db, plan).await
}
