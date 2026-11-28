//! Durable send gate for password reset email only.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use telegraph_domain::{
    entity::communication::EmailCommunication, port::communication::ResetEmailOutcome, DomainError,
    EmailService,
};
use tokio::time::{timeout_at, Instant};
use uuid::Uuid;

const SUBMISSION_SECONDS: u32 = 30;
const KNOWN_COOLDOWN_SECONDS: i64 = 60;
const UNKNOWN_COOLDOWN_SECONDS: i64 = 120;
const MAX_ATTEMPTS: i32 = 3;

/// Coordinates reset senders through Telegraph's shared write database.
pub struct ResetEmailDelivery {
    writer: Arc<DatabaseConnection>,
}

impl ResetEmailDelivery {
    #[must_use]
    pub const fn new(writer: Arc<DatabaseConnection>) -> Self {
        Self { writer }
    }

    /// Send a reset email only after a durable event and recipient claim.
    ///
    /// # Errors
    ///
    /// Returns a sanitized error if the gate cannot be updated or a definite
    /// transient rejection can still be retried.
    pub async fn deliver(
        &self,
        event: Uuid,
        issued_at: DateTime<Utc>,
        email: &EmailCommunication,
        email_service: &EmailService,
    ) -> Result<(), DomainError> {
        let recipient = email
            .recipient
            .email
            .as_deref()
            .ok_or_else(|| DomainError::invalid_recipient("missing reset email address"))?
            .trim()
            .to_lowercase();
        let deadline = Instant::now() + Duration::from_secs(u64::from(SUBMISSION_SECONDS));
        let attempt = Uuid::new_v4();
        let Some(attempts) = self.claim(event, attempt, &recipient, issued_at).await? else {
            return Ok(());
        };
        let outcome = if Instant::now() >= deadline {
            ResetEmailOutcome::RetryableRejection
        } else {
            timeout_at(deadline, email_service.submit_reset_email(email))
                .await
                .unwrap_or(ResetEmailOutcome::Unknown)
        };
        if matches!(outcome, ResetEmailOutcome::Unknown) {
            tracing::warn!(event_id = %event, "Reset email submission outcome is unknown; suppressing replay");
        }
        let retry = self
            .finish(event, attempt, &recipient, attempts, outcome)
            .await?;
        if retry {
            return Err(DomainError::infrastructure_error(
                "reset email temporarily rejected",
            ));
        }
        Ok(())
    }

    async fn claim(
        &self,
        event: Uuid,
        attempt: Uuid,
        recipient: &str,
        issued_at: DateTime<Utc>,
    ) -> Result<Option<i32>, DomainError> {
        let tx = self.writer.begin().await.map_err(gate_error)?;
        // Default to no replay. Only a recorded definite transient rejection
        // can reopen this event, including if the sender dies after committing.
        let row = tx
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO password_reset_delivery_events AS e (event_id, attempts, retryable)
                 VALUES ($1, 1, false)
                 ON CONFLICT (event_id) DO UPDATE SET attempts = e.attempts + 1, retryable = false
                 WHERE e.retryable AND e.attempts < $2
                 RETURNING attempts",
                [event.into(), MAX_ATTEMPTS.into()],
            ))
            .await
            .map_err(gate_error)?;
        let Some(row) = row else {
            tx.rollback().await.map_err(gate_error)?;
            return Ok(None);
        };
        let attempts = row.try_get::<i32>("", "attempts").map_err(gate_error)?;

        // Release eligibility after the local submission budget plus the
        // unknown-outcome pause if the process dies without recording a result.
        // This permits only a different event, never takeover of the send.
        let updated = tx
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO password_reset_delivery_recipients AS r
                     (recipient, active_attempt, available_at)
                 VALUES ($1, $2, clock_timestamp() + $3::bigint * interval '1 second')
                 ON CONFLICT (recipient) DO UPDATE
                 SET active_attempt = $2,
                     available_at = clock_timestamp() + $3::bigint * interval '1 second',
                     discard_issued_before = CASE WHEN r.active_attempt IS NULL
                         THEN r.discard_issued_before ELSE r.available_at END
                 WHERE r.available_at <= clock_timestamp()
                   AND $4 >= CASE WHEN r.active_attempt IS NULL
                       THEN COALESCE(r.discard_issued_before, '-infinity'::timestamptz)
                       ELSE r.available_at END",
                [
                    recipient.into(),
                    attempt.into(),
                    (i64::from(SUBMISSION_SECONDS) + UNKNOWN_COOLDOWN_SECONDS).into(),
                    issued_at.into(),
                ],
            ))
            .await
            .map_err(gate_error)?;
        // A colliding distinct event is consumed without moving the window.
        tx.commit().await.map_err(gate_error)?;
        Ok((updated.rows_affected() == 1).then_some(attempts))
    }

    async fn finish(
        &self,
        event: Uuid,
        attempt: Uuid,
        recipient: &str,
        attempts: i32,
        outcome: ResetEmailOutcome,
    ) -> Result<bool, DomainError> {
        let cooldown = match outcome {
            ResetEmailOutcome::Accepted => KNOWN_COOLDOWN_SECONDS,
            ResetEmailOutcome::Unknown => UNKNOWN_COOLDOWN_SECONDS,
            ResetEmailOutcome::RetryableRejection | ResetEmailOutcome::PermanentRejection => 0,
        };
        let tx = self.writer.begin().await.map_err(gate_error)?;
        let can_retry =
            matches!(outcome, ResetEmailOutcome::RetryableRejection) && attempts < MAX_ATTEMPTS;
        if can_retry {
            // Lock event before recipient, matching the order used at claim.
            tx.execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE password_reset_delivery_events SET retryable = true WHERE event_id = $1",
                [event.into()],
            ))
            .await
            .map_err(gate_error)?;
        }
        let updated = tx
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE password_reset_delivery_recipients
                 SET active_attempt = NULL,
                     available_at = statement_timestamp() + $3::bigint * interval '1 second',
                     discard_issued_before = CASE WHEN $3 > 0
                         THEN statement_timestamp() + $3::bigint * interval '1 second'
                         ELSE discard_issued_before END
                 WHERE recipient = $1 AND active_attempt = $2",
                [recipient.into(), attempt.into(), cooldown.into()],
            ))
            .await
            .map_err(gate_error)?;
        if updated.rows_affected() != 1 {
            tx.rollback().await.map_err(gate_error)?;
            return Ok(false);
        }
        tx.commit().await.map_err(gate_error)?;
        Ok(can_retry)
    }
}

fn gate_error(_: sea_orm::DbErr) -> DomainError {
    DomainError::infrastructure_error("reset email delivery state unavailable")
}
