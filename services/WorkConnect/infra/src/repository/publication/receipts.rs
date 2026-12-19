use sqlx::{PgConnection, Row};
use uuid::Uuid;
use work_connect_domain::provisioning::{
    Binding, ControlReceipt, Delta, Envelope, Facts, Input, Position, Reason, Receipt, MAX_PENDING,
};

use super::{counter, read_counter, unavailable, Action};

pub(super) async fn pending(db: &mut PgConnection, facts: &mut Facts) -> Result<(), Reason> {
    let binding = facts.head.binding;
    let rows = sqlx::query(
        "SELECT predecessor, source_position FROM work_connect_receipts
         WHERE organization_id = $1 AND population_id = $2 AND epoch = $3
           AND predecessor IS NOT NULL LIMIT $4",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(i64::try_from(MAX_PENDING + 1).map_err(unavailable)?)
    .fetch_all(db)
    .await
    .map_err(unavailable)?;
    if rows.len() > MAX_PENDING {
        return Err(Reason::Unavailable);
    }
    for row in rows {
        let from = Position(read_counter(&row, "predecessor")?);
        let to = Position(read_counter(&row, "source_position")?);
        if from < facts.head.cursor || facts.pending.insert(from, to).is_some() {
            return Err(Reason::Unavailable);
        }
    }
    Ok(())
}

pub(super) async fn successor(
    db: &mut PgConnection,
    facts: &Facts,
) -> Result<Option<Delta>, Reason> {
    let Some(position) = facts.pending.get(&facts.head.cursor) else {
        return Ok(None);
    };
    let binding = facts.head.binding;
    let payload: String = sqlx::query_scalar(
        "SELECT pending_delta FROM work_connect_receipts WHERE organization_id = $1
         AND population_id = $2 AND epoch = $3 AND source_position = $4",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(counter(position.0)?)
    .fetch_one(db)
    .await
    .map_err(unavailable)?;
    let delta: Delta = serde_json::from_str(&payload).map_err(unavailable)?;
    if delta.envelope.binding != binding
        || delta.envelope.position != *position
        || delta.predecessor != Some(facts.head.cursor)
    {
        return Err(Reason::Unavailable);
    }
    Ok(Some(delta))
}

pub(super) async fn lookup(
    db: &mut PgConnection,
    facts: &mut Facts,
    envelope: Envelope,
) -> Result<(), Reason> {
    let binding = facts.head.binding;
    let epoch = counter(binding.epoch.0)?;
    let by_operation: Option<i64> = sqlx::query_scalar(
        "SELECT source_position FROM work_connect_operations WHERE organization_id = $1
         AND population_id = $2 AND epoch = $3 AND operation = $4",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(epoch)
    .bind(envelope.operation)
    .fetch_optional(&mut *db)
    .await
    .map_err(unavailable)?;
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT source_position, receipt FROM work_connect_receipts WHERE organization_id = $1
         AND population_id = $2 AND epoch = $3 AND source_position IN ($4, $5)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(epoch)
    .bind(counter(envelope.position.0)?)
    .bind(by_operation)
    .fetch_all(db)
    .await
    .map_err(unavailable)?;
    for (position, payload) in rows {
        let receipt: Receipt = serde_json::from_str(&payload).map_err(unavailable)?;
        if receipt.envelope.binding != binding || counter(receipt.envelope.position.0)? != position
        {
            return Err(Reason::Unavailable);
        }
        if Some(position) == by_operation {
            facts.lookup.operation = Some(receipt);
        }
        if receipt.envelope.position == envelope.position {
            facts.lookup.position = Some(receipt);
        }
    }
    Ok(())
}

pub(super) async fn alias(
    db: &mut PgConnection,
    receipt: &Receipt,
    id: Uuid,
) -> Result<(), Reason> {
    let envelope = receipt.envelope;
    let binding = envelope.binding;
    sqlx::query(
        "INSERT INTO work_connect_operations
         (organization_id, population_id, epoch, operation, source_position)
         VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(id)
    .bind(counter(envelope.position.0)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}

pub(super) async fn store(
    db: &mut PgConnection,
    receipt: &Receipt,
    held: Option<&Input>,
) -> Result<(), Reason> {
    let envelope = receipt.envelope;
    let binding = envelope.binding;
    let (predecessor, payload) = if let Some(Input::Delta(delta)) = held {
        let from = delta.predecessor.ok_or(Reason::Conflict)?;
        (
            Some(counter(from.0)?),
            Some(serde_json::to_string(delta).map_err(unavailable)?),
        )
    } else {
        (None, None)
    };
    sqlx::query(
        "INSERT INTO work_connect_receipts
         (organization_id, population_id, epoch, source_position, receipt, predecessor, pending_delta)
         VALUES ($1,$2,$3,$4,$5,$6,$7)
         ON CONFLICT (organization_id, population_id, epoch, source_position)
         DO UPDATE SET receipt = EXCLUDED.receipt, predecessor = NULL, pending_delta = NULL",
    )
    .bind(binding.scope.organization).bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?).bind(counter(envelope.position.0)?)
    .bind(serde_json::to_string(receipt).map_err(unavailable)?)
    .bind(predecessor).bind(payload)
    .execute(&mut *db).await.map_err(unavailable)?;
    alias(db, receipt, envelope.operation).await
}

pub(super) async fn control(
    db: &mut PgConnection,
    facts: &mut Facts,
    (control, action): Action,
) -> Result<(), Reason> {
    let binding = facts.head.binding;
    let row = sqlx::query(
        "SELECT principal, fence, digest, report FROM work_connect_controls
         WHERE organization_id = $1 AND population_id = $2 AND epoch = $3
           AND action = $4 AND control_id = $5",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(action)
    .bind(control.id)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?;
    if let Some(row) = row {
        let principal: &[u8] = row.try_get("principal").map_err(unavailable)?;
        if principal != control.admin.principal.as_bytes()
            || read_counter(&row, "fence")? != control.admin.fence
        {
            return Err(Reason::Conflict);
        }
        let digest: &[u8] = row.try_get("digest").map_err(unavailable)?;
        let report: &str = row.try_get("report").map_err(unavailable)?;
        facts.lookup.control = Some(ControlReceipt {
            control,
            digest: digest.try_into().map_err(unavailable)?,
            report: serde_json::from_str(report).map_err(unavailable)?,
        });
    }
    Ok(())
}

pub(super) async fn save_control(
    db: &mut PgConnection,
    binding: &Binding,
    receipt: &ControlReceipt,
    input: &Input,
) -> Result<(), Reason> {
    let (action, evidence) = match input {
        Input::ConfirmCut(_, review, cut) => (
            "confirm",
            serde_json::to_string(&(cut.run, review.digest, review.revision)),
        ),
        Input::ApproveRecovery(_, proof) => (
            "recover",
            serde_json::to_string(&(&proof.person, proof.withdrawal, proof.active)),
        ),
        _ => return Err(Reason::Unavailable),
    };
    let control = receipt.control;
    sqlx::query(
        "INSERT INTO work_connect_controls
         (organization_id, population_id, epoch, action, control_id, principal, fence,
          digest, report, evidence) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(action)
    .bind(control.id)
    .bind(control.admin.principal.as_bytes())
    .bind(counter(control.admin.fence)?)
    .bind(receipt.digest.as_slice())
    .bind(serde_json::to_string(&receipt.report).map_err(unavailable)?)
    .bind(evidence.map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}
