//! Writer-backed reservation and completion fencing. No transaction spans SMTP.

use async_trait::async_trait;
use iam_domain::{
    entity::events::reset_delivery::ResetDeliveryOutcome, error::DomainError,
    port::ResetDeliveryAuthority,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use std::sync::Arc;
use uuid::Uuid;

pub struct PostgresResetDeliveryAuthority {
    db: Arc<DatabaseConnection>,
}

impl PostgresResetDeliveryAuthority {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    // All mutations acquire the recipient before the event. The event's binding
    // is inserted once by issuance and cannot be supplied or changed by callers.
    async fn lock_recipient(
        txn: &DatabaseTransaction,
        event_id: Uuid,
    ) -> Result<bool, DomainError> {
        txn.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT c.normalized_email FROM password_reset_email_cooldowns c \
             JOIN password_reset_delivery_events e USING (normalized_email) \
             WHERE e.event_id = $1 FOR UPDATE OF c",
            [event_id.into()],
        ))
        .await
        .map(|row| row.is_some())
        .map_err(|_| delivery_error())
    }
}

fn delivery_error() -> DomainError {
    // Driver errors may contain recipient bindings. Never propagate them.
    DomainError::RepositoryError("password reset delivery authority unavailable".to_owned())
}

#[async_trait]
impl ResetDeliveryAuthority for PostgresResetDeliveryAuthority {
    async fn claim(&self, event_id: Uuid, attempt_id: Uuid) -> Result<bool, DomainError> {
        let txn = self.db.begin().await.map_err(|_| delivery_error())?;
        if !Self::lock_recipient(&txn, event_id).await? {
            txn.rollback().await.map_err(|_| delivery_error())?;
            return Ok(false);
        }
        // The clock is sampled after acquiring the common issuance/delivery lock.
        // A grant burns this attempt before returning; replay never grants again.
        let granted = txn
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "WITH stamp AS MATERIALIZED (SELECT clock_timestamp() AS now), \
             granted AS ( \
                 UPDATE password_reset_delivery_events e \
                 SET attempts = e.attempts + 1, retryable = FALSE, active_attempt = $2, \
                     attempt_started_at = stamp.now, \
                     attempted_ids = array_append(e.attempted_ids, $2), \
                     reservation_expires_at = stamp.now + interval '150 seconds' \
                 FROM password_reset_email_cooldowns c, stamp \
                 WHERE e.event_id = $1 AND c.normalized_email = e.normalized_email \
                   AND (e.attempts = 0 OR e.retryable) AND e.attempts < 3 \
                   AND e.active_attempt IS NULL \
                   AND NOT ($2 = ANY(e.attempted_ids)) \
                   AND c.delivery_available_at <= stamp.now \
                    AND (c.active_attempt IS NULL OR e.issued_at >= c.delivery_available_at) \
                    AND (e.issued_at >= c.discard_issued_before \
                        OR e.attempt_started_at = c.discard_issued_before) \
                 RETURNING e.normalized_email, e.reservation_expires_at \
             ) \
             UPDATE password_reset_email_cooldowns c \
             SET active_attempt = $2, delivery_available_at = granted.reservation_expires_at, \
                 discard_issued_before = GREATEST(c.discard_issued_before, stamp.now) \
             FROM granted, stamp WHERE c.normalized_email = granted.normalized_email \
             RETURNING TRUE AS granted",
                [event_id.into(), attempt_id.into()],
            ))
            .await
            .map_err(|_| delivery_error())?
            .is_some();
        txn.commit().await.map_err(|_| delivery_error())?;
        Ok(granted)
    }

    async fn complete(
        &self,
        event_id: Uuid,
        attempt_id: Uuid,
        outcome: ResetDeliveryOutcome,
    ) -> Result<bool, DomainError> {
        let txn = self.db.begin().await.map_err(|_| delivery_error())?;
        if !Self::lock_recipient(&txn, event_id).await? {
            txn.rollback().await.map_err(|_| delivery_error())?;
            return Ok(false);
        }
        let (pause_seconds, retryable) = match outcome {
            ResetDeliveryOutcome::Accepted => (60_i32, false),
            ResetDeliveryOutcome::Unknown => (120, false),
            ResetDeliveryOutcome::RetryableRejection => (0, true),
            ResetDeliveryOutcome::PermanentRejection => (0, false),
        };
        let result = txn
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "WITH stamp AS MATERIALIZED (SELECT clock_timestamp() AS now), \
             completed AS ( \
                 UPDATE password_reset_delivery_events e \
                 SET active_attempt = NULL, retryable = ($4 AND e.attempts < 3) \
                 FROM password_reset_email_cooldowns c, stamp \
                 WHERE e.event_id = $1 AND e.active_attempt = $2 \
                   AND c.normalized_email = e.normalized_email AND c.active_attempt = $2 \
                   AND e.reservation_expires_at > stamp.now \
                   AND c.delivery_available_at > stamp.now \
                 RETURNING e.normalized_email, e.retryable \
             ) \
             UPDATE password_reset_email_cooldowns c \
             SET active_attempt = NULL, \
                  delivery_available_at = stamp.now + $3::integer * interval '1 second', \
                  discard_issued_before = CASE WHEN $3 > 0 \
                      THEN stamp.now + $3::integer * interval '1 second' \
                      ELSE c.discard_issued_before END \
             FROM completed, stamp WHERE c.normalized_email = completed.normalized_email \
             RETURNING completed.retryable AS retry",
                [
                    event_id.into(),
                    attempt_id.into(),
                    pause_seconds.into(),
                    retryable.into(),
                ],
            ))
            .await
            .map_err(|_| delivery_error())?;
        let retry = result
            .map(|row| row.try_get::<bool>("", "retry"))
            .transpose()
            .map_err(|_| delivery_error())?
            .unwrap_or(false);
        txn.commit().await.map_err(|_| delivery_error())?;
        Ok(retry)
    }
}
