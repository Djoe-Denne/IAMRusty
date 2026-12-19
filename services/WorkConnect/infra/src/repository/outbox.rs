//! `SQLx` adapter for the `RustyCog` outbox, using `WorkConnect`'s writer transaction.

use rustycog::{events::DomainEvent, outbox::StoredOutboxEvent};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgRow, PgConnection, Postgres, Row, Transaction};
use std::collections::HashMap;
use uuid::Uuid;
use work_connect_domain::provisioning::{Counts, Publication, Reason, MAX_RECORDS};

use super::{
    claims::{counter, unavailable},
    Store,
};

const EVENT_TYPE: &str = "work_connect.directory_revision_published";
const VERSION: i32 = 1;
const MAX_NOTICE_BYTES: i32 = 1024;
const LEASE_SECONDS: i32 = 30;
const RETRY_SECONDS: i32 = 5;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionNotice {
    organization_id: Uuid,
    population_id: Uuid,
    binding_epoch: i64,
    directory_revision: i64,
    counts: ChangeCounts,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeCounts {
    people: u32,
    groups: u32,
    edges: u32,
    withdrawals: u32,
}

impl RevisionNotice {
    fn new(plan: &Publication) -> Result<Self, Reason> {
        let (scope, revision) = plan.intent();
        let Counts {
            people,
            groups,
            edges,
            withdrawals,
        } = plan.report.counts;
        let bounded = |count| u32::try_from(count).map_err(unavailable);
        Ok(Self {
            organization_id: scope.organization,
            population_id: scope.population,
            binding_epoch: counter(plan.next.binding.epoch.0)?,
            directory_revision: counter(revision.0)?,
            counts: ChangeCounts {
                people: bounded(people)?,
                groups: bounded(groups)?,
                edges: bounded(edges)?,
                withdrawals: bounded(withdrawals)?,
            },
        })
    }

    fn check(&self) -> Result<(), Reason> {
        let changes = u64::from(self.counts.people)
            + u64::from(self.counts.groups)
            + u64::from(self.counts.edges);
        if self.organization_id.is_nil()
            || self.population_id.is_nil()
            || self.binding_epoch <= 0
            || self.directory_revision <= 0
            || changes > 2 * MAX_RECORDS as u64
            || u64::from(self.counts.withdrawals) > 2 * MAX_RECORDS as u64
        {
            return Err(Reason::Unavailable);
        }
        Ok(())
    }
}

pub(super) async fn record(db: &mut PgConnection, plan: &Publication) -> Result<(), Reason> {
    let payload = RevisionNotice::new(plan)?;
    payload.check()?;
    // A replay never re-enters publication. The journal's unique revision
    // and this row commit together; a rolled-back identity is never visible.
    let id = Uuid::new_v4();
    let rows = sqlx::query(
        "INSERT INTO rustycog_outbox_events
         (id, event_id, event_type, aggregate_id, version, occurred_at, payload_json,
          metadata_json, status)
         VALUES ($1, $1, $2, $3, $4, clock_timestamp(), $5::text::jsonb, '{}'::jsonb, 'pending')",
    )
    .bind(id)
    .bind(EVENT_TYPE)
    .bind(payload.population_id)
    .bind(VERSION)
    .bind(serde_json::to_string(&payload).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if rows != 1 {
        return Err(Reason::Unavailable);
    }
    Ok(())
}

/// One leased notification. The private claim token changes on every retry;
/// the enclosed `RustyCog` event identity and payload do not change.
pub struct RevisionClaim {
    event: StoredOutboxEvent,
    token: Uuid,
}

impl RevisionClaim {
    /// Event suitable for a real `RustyCog` publisher.
    #[must_use]
    pub fn event(&self) -> &dyn DomainEvent {
        &self.event
    }

    fn decode(row: &PgRow, token: Uuid) -> Result<Self, Reason> {
        let aggregate_id = row.try_get("aggregate_id").map_err(unavailable)?;
        let payload: &str = row.try_get("payload").map_err(unavailable)?;
        let notice: RevisionNotice = serde_json::from_str(payload).map_err(unavailable)?;
        notice.check()?;
        if notice.population_id != aggregate_id {
            return Err(Reason::Unavailable);
        }
        Ok(Self {
            event: StoredOutboxEvent {
                id: row.try_get("id").map_err(unavailable)?,
                event_id: row.try_get("event_id").map_err(unavailable)?,
                event_type: EVENT_TYPE.to_owned(),
                aggregate_id,
                version: VERSION,
                occurred_at: row.try_get("occurred_at").map_err(unavailable)?,
                payload_json: serde_json::to_value(notice).map_err(unavailable)?,
                metadata: HashMap::new(),
            },
            token,
        })
    }
}

impl Store {
    /// Claim one due revision notification without waiting for another claimant.
    /// No broker send occurs here. An expired lease can be reclaimed.
    ///
    /// # Errors
    /// Returns unavailable if the writer cannot confirm the claim, or if an
    /// invalid stored notification was quarantined.
    pub async fn claim_revision_notification(&self) -> Result<Option<RevisionClaim>, Reason> {
        let token = Uuid::new_v4();
        let mut tx = self.outbox_transaction().await?;
        let row = sqlx::query(
            "WITH ready AS (
                SELECT id FROM rustycog_outbox_events
                WHERE event_type = $1 AND version = $2
                    AND status IN ('pending', 'failed', 'publishing')
                    AND next_attempt_at <= statement_timestamp()
                    AND (status <> 'publishing' OR locked_until <= statement_timestamp())
                ORDER BY next_attempt_at, created_at, id
                LIMIT 1 FOR UPDATE SKIP LOCKED
             )
             UPDATE rustycog_outbox_events AS e SET status = 'publishing',
                 attempts = LEAST(e.attempts::bigint + 1, 2147483647)::integer,
                 locked_by = $3,
                 locked_until = statement_timestamp() + $4::integer * interval '1 second',
                 next_attempt_at = statement_timestamp() + $4::integer * interval '1 second',
                 updated_at = clock_timestamp()
             FROM ready WHERE e.id = ready.id
             RETURNING e.id, e.event_id, e.aggregate_id, e.occurred_at,
                 CASE WHEN octet_length(e.payload_json::text) <= $5
                      THEN e.payload_json::text END AS payload",
        )
        .bind(EVENT_TYPE)
        .bind(VERSION)
        .bind(token.to_string())
        .bind(LEASE_SECONDS)
        .bind(MAX_NOTICE_BYTES)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?;
        let claim = row
            .as_ref()
            .map(|row| RevisionClaim::decode(row, token))
            .transpose();
        if claim.is_err() {
            let id: Uuid = row
                .ok_or(Reason::Unavailable)?
                .try_get("id")
                .map_err(unavailable)?;
            quarantine(&mut tx, id).await?;
        }
        // Do not hand a publisher an event with an uncommitted claim.
        tx.commit().await.map_err(unavailable)?;
        claim
    }

    async fn outbox_transaction(&self) -> Result<Transaction<'_, Postgres>, Reason> {
        let mut tx = self.0.begin().await.map_err(unavailable)?;
        sqlx::raw_sql("SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        Ok(tx)
    }

    /// Acknowledge only after a real broker has accepted the event.
    /// `false` means no acknowledgement was recorded (busy or stale claim).
    ///
    /// # Errors
    /// Returns unavailable if the writer cannot confirm the update.
    pub async fn acknowledge_revision_notification(
        &self,
        claim: &RevisionClaim,
    ) -> Result<bool, Reason> {
        self.finish_revision_notification(claim, true).await
    }

    /// Release a current claim for delayed retry of the same event. No
    /// publisher error text is persisted. `false` means no update was recorded.
    ///
    /// # Errors
    /// Returns unavailable if the writer cannot confirm the update.
    pub async fn fail_revision_notification(&self, claim: &RevisionClaim) -> Result<bool, Reason> {
        self.finish_revision_notification(claim, false).await
    }

    async fn finish_revision_notification(
        &self,
        claim: &RevisionClaim,
        accepted: bool,
    ) -> Result<bool, Reason> {
        let mut tx = self.outbox_transaction().await?;
        let rows = sqlx::query(
            "WITH owned AS (
                SELECT id, locked_until FROM rustycog_outbox_events
                WHERE id = $1 AND event_id = $2 AND event_type = $3 AND version = $4
                    AND locked_by = $5 AND status = 'publishing'
                FOR UPDATE SKIP LOCKED
             )
             UPDATE rustycog_outbox_events AS e SET
                 status = CASE WHEN $6 THEN 'published' ELSE 'failed' END,
                 last_error = CASE WHEN $6 THEN NULL ELSE 'publisher_failed' END,
                 next_attempt_at = CASE WHEN $6 THEN e.next_attempt_at
                     ELSE clock_timestamp() + $7::integer * interval '1 second' END,
                 locked_by = NULL, locked_until = NULL, updated_at = clock_timestamp()
             FROM owned WHERE e.id = owned.id AND owned.locked_until > clock_timestamp()",
        )
        .bind(claim.event.id)
        .bind(claim.event.event_id)
        .bind(EVENT_TYPE)
        .bind(VERSION)
        .bind(claim.token.to_string())
        .bind(accepted)
        .bind(RETRY_SECONDS)
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?
        .rows_affected();
        tx.commit().await.map_err(unavailable)?;
        Ok(rows == 1)
    }
}

async fn quarantine(db: &mut PgConnection, id: Uuid) -> Result<(), Reason> {
    let rows = sqlx::query(
        "UPDATE rustycog_outbox_events SET status = 'failed',
             last_error = 'invalid_notification', next_attempt_at = 'infinity',
             locked_by = NULL, locked_until = NULL, updated_at = clock_timestamp()
         WHERE id = $1 AND status = 'publishing'",
    )
    .bind(id)
    .execute(db)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if rows != 1 {
        return Err(Reason::Unavailable);
    }
    Ok(())
}
