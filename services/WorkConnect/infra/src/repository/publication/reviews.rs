use sqlx::PgConnection;
use uuid::Uuid;
use work_connect_domain::provisioning::{Envelope, Facts, Outcome, Reason, Receipt};

use super::{counter, unavailable};

pub(super) async fn lookup(
    db: &mut PgConnection,
    facts: &mut Facts,
    envelope: Envelope,
    include_position: bool,
) -> Result<(), Reason> {
    let binding = facts.head.binding;
    let epoch = counter(binding.epoch.0)?;
    let position = counter(envelope.position.0)?;
    let rows: Vec<(i64, String, bool, bool)> = sqlx::query_as(
        "SELECT r.source_position, r.receipt, o.operation IS NOT NULL,
                COALESCE(r.source_position = $5 AND r.reviewed_revision = $6, false)
         FROM work_connect_snapshot_reviews r
         LEFT JOIN work_connect_snapshot_review_operations o
           ON (o.organization_id, o.population_id, o.epoch, o.candidate)
            = (r.organization_id, r.population_id, r.epoch, r.candidate)
           AND o.operation = $4
         WHERE r.organization_id = $1 AND r.population_id = $2 AND r.epoch = $3
           AND (o.operation IS NOT NULL
                OR (r.source_position = $5 AND r.reviewed_revision = $6))",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(epoch)
    .bind(envelope.operation)
    .bind(include_position.then_some(position))
    .bind(counter(facts.head.revision.0)?)
    .fetch_all(db)
    .await
    .map_err(unavailable)?;
    for (stored_position, payload, by_operation, by_position) in rows {
        let receipt: Receipt = serde_json::from_str(&payload).map_err(unavailable)?;
        if receipt.envelope.binding != binding
            || counter(receipt.envelope.position.0)? != stored_position
        {
            return Err(Reason::Unavailable);
        }
        if by_operation {
            facts.lookup.review_operation = Some(receipt);
        }
        if by_position {
            facts.lookup.review_position = Some(receipt);
        }
    }
    Ok(())
}

pub(super) async fn hold(db: &mut PgConnection, receipt: &Receipt) -> Result<(), Reason> {
    let envelope = receipt.envelope;
    let binding = envelope.binding;
    let Outcome::PendingReview(revision) = receipt.outcome else {
        return Err(Reason::Conflict);
    };
    sqlx::query(
        "INSERT INTO work_connect_snapshot_reviews
           (organization_id, population_id, epoch, candidate, reviewed_revision, source_position, receipt)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(envelope.operation)
    .bind(counter(revision.0)?)
    .bind(counter(envelope.position.0)?)
    .bind(serde_json::to_string(receipt).map_err(unavailable)?)
    .execute(&mut *db)
    .await
    .map_err(unavailable)?;
    alias(db, receipt, envelope.operation).await
}

pub(super) async fn alias(
    db: &mut PgConnection,
    receipt: &Receipt,
    id: Uuid,
) -> Result<(), Reason> {
    let envelope = receipt.envelope;
    let binding = envelope.binding;
    sqlx::query(
        "INSERT INTO work_connect_snapshot_review_operations
           (organization_id, population_id, epoch, operation, candidate)
         VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(id)
    .bind(envelope.operation)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}

pub(super) async fn publish(db: &mut PgConnection, receipt: &Receipt) -> Result<(), Reason> {
    let envelope = receipt.envelope;
    let binding = envelope.binding;
    let result = sqlx::query(
        "UPDATE work_connect_snapshot_reviews SET receipt = $5
         WHERE organization_id = $1 AND population_id = $2 AND epoch = $3
           AND candidate = $4",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(envelope.operation)
    .bind(serde_json::to_string(receipt).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Reason::Stale);
    }
    Ok(())
}
