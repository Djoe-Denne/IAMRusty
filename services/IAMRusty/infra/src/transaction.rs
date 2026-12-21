pub(crate) mod verification;

use async_trait::async_trait;
use delivery_envelope::SealingKey;
use iam_domain::{
    entity::{
        events::{IamDomainEvent, PasswordResetRequestedEvent},
        password_reset_token::PasswordResetToken,
    },
    error::DomainError,
    service::{EmailConfirmation, IamOutboxUnitOfWork, PasswordResetRequestOutcome},
};
use rustycog::db::DbConnectionPool;
use rustycog::events::event::DomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};

use crate::repository::password_reset_token_write::PasswordResetTokenWriteRepositoryImpl;

#[derive(Clone)]
pub struct IamOutboxUnitOfWorkImpl {
    db: DbConnectionPool,
    outbox: OutboxRecorder,
    delivery: Option<SealingKey>,
}

impl IamOutboxUnitOfWorkImpl {
    pub const fn new(db: DbConnectionPool, outbox: OutboxRecorder) -> Self {
        Self {
            db,
            outbox,
            delivery: None,
        }
    }

    #[must_use]
    pub const fn with_delivery(mut self, key: Option<SealingKey>) -> Self {
        self.delivery = key;
        self
    }

    #[must_use]
    pub fn delivery_key(&self) -> Option<SealingKey> {
        self.delivery.clone()
    }

    async fn persist_reset_intent(
        &self,
        txn: &DatabaseTransaction,
        normalized_email: &str,
        token: &PasswordResetToken,
        event: PasswordResetRequestedEvent,
    ) -> Result<PasswordResetRequestOutcome, DomainError> {
        if !eligible_reset_recipient(txn, normalized_email, token, &event).await? {
            return Ok(PasswordResetRequestOutcome::Suppressed);
        }
        let claim = txn
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO password_reset_email_cooldowns (normalized_email, last_issued_at) \
                 VALUES ($1, clock_timestamp()) \
                 ON CONFLICT (normalized_email) DO UPDATE \
                 SET last_issued_at = clock_timestamp() \
                 WHERE password_reset_email_cooldowns.last_issued_at \
                        <= clock_timestamp() - interval '60 seconds' \
                   AND password_reset_email_cooldowns.delivery_available_at <= clock_timestamp()",
                [normalized_email.into()],
            ))
            .await
            .map_err(|_| reset_issue_error("claim"))?;
        if claim.rows_affected() == 0 {
            return Ok(PasswordResetRequestOutcome::Suppressed);
        }

        PasswordResetTokenWriteRepositoryImpl::to_active_model_insert(token)
            .insert(txn)
            .await
            .map_err(|_| reset_issue_error("insert token"))?;
        let event_id = event.event_id();
        self.outbox
            .record(txn, &IamDomainEvent::PasswordResetRequested(event))
            .await
            .map_err(|_| reset_issue_error("record outbox intent"))?;

        // A fresh INSERT can wait on a competing transaction that rolls back.
        // Sample again with the lock held, after token and outbox writes, so
        // neither that wait nor outbox work ages the committed anchor.
        let anchored = txn
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE password_reset_email_cooldowns SET last_issued_at = clock_timestamp() \
                 WHERE normalized_email = $1",
                [normalized_email.into()],
            ))
            .await
            .map_err(|_| reset_issue_error("anchor"))?;
        if anchored.rows_affected() != 1 {
            return Err(reset_issue_error("anchor"));
        }
        // The generation comes from the same locked writer row, never from the
        // event payload's application clock. Rollback removes all three writes.
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO password_reset_delivery_events (event_id, normalized_email, issued_at) \
             SELECT $1, normalized_email, last_issued_at \
             FROM password_reset_email_cooldowns WHERE normalized_email = $2",
            [event_id.into(), normalized_email.into()],
        ))
        .await
        .map_err(|_| reset_issue_error("register delivery event"))?;
        Ok(PasswordResetRequestOutcome::Issued)
    }
}

async fn eligible_reset_recipient(
    txn: &DatabaseTransaction,
    normalized_email: &str,
    token: &PasswordResetToken,
    event: &PasswordResetRequestedEvent,
) -> Result<bool, DomainError> {
    if token.user_id != event.user_id
        || token.expires_at != event.expires_at
        || normalized_email != event.email.trim().to_lowercase()
    {
        return Ok(false);
    }
    // Follow IAM's account -> address -> cooldown order on the primary writer.
    // Replica lookups in the application are hints, never issuance authority.
    let account = txn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM users WHERE id=$1 AND password_hash IS NOT NULL FOR UPDATE",
            [token.user_id.into()],
        ))
        .await
        .map_err(|_| reset_issue_error("lock eligible account"))?;
    if account.is_none() {
        return Ok(false);
    }
    // Exact stored recipient and owner, not the normalized cooldown identity.
    // This also fences address deletion, reassignment and verification changes
    // until the token and its delivery intent have committed together.
    let address = txn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM user_emails WHERE user_id=$1 AND email=$2 AND is_verified FOR UPDATE",
            [token.user_id.into(), event.email.as_str().into()],
        ))
        .await
        .map_err(|_| reset_issue_error("lock eligible recipient"))?;
    Ok(address.is_some())
}

fn reset_issue_error(stage: &str) -> DomainError {
    // A driver or recorder error can contain the address or event payload.
    DomainError::RepositoryError(format!("password reset issuance failed: {stage}"))
}

#[async_trait]
impl IamOutboxUnitOfWork for IamOutboxUnitOfWorkImpl {
    async fn resend_verification(&self, email: &str) -> Result<(), DomainError> {
        let txn = self
            .db
            .begin_write_transaction()
            .await
            .map_err(|_| verification::failure())?;
        verification::resend(&txn, email, self.delivery.as_ref()).await?;
        txn.commit().await.map_err(|_| verification::failure())
    }

    async fn confirm_email(
        &self,
        email: &str,
        digest: &str,
    ) -> Result<EmailConfirmation, DomainError> {
        let txn = self
            .db
            .begin_write_transaction()
            .await
            .map_err(|_| verification::failure())?;
        let result = verification::confirm(&txn, email, digest).await?;
        txn.commit().await.map_err(|_| verification::failure())?;
        Ok(result)
    }

    async fn record_event(&self, event: Box<dyn DomainEvent + 'static>) -> Result<(), DomainError> {
        let txn = self.db.begin_write_transaction().await.map_err(|e| {
            DomainError::RepositoryError(format!("failed to begin outbox transaction: {e}"))
        })?;

        let result = self.outbox.record(&txn, event.as_ref()).await.map_err(|e| {
            DomainError::RepositoryError(format!("failed to record IAMRusty outbox event: {e}"))
        });

        match result {
            Ok(()) => {
                txn.commit().await.map_err(|e| {
                    DomainError::RepositoryError(format!(
                        "failed to commit outbox transaction: {e}"
                    ))
                })?;
                Ok(())
            }
            Err(error) => {
                if let Err(rollback_error) = txn.rollback().await {
                    tracing::error!(
                        "failed to rollback IAMRusty outbox transaction: {}",
                        rollback_error
                    );
                }
                Err(error)
            }
        }
    }

    async fn issue_password_reset_email(
        &self,
        normalized_email: &str,
        token: &PasswordResetToken,
        event: PasswordResetRequestedEvent,
    ) -> Result<PasswordResetRequestOutcome, DomainError> {
        let txn = self
            .db
            .begin_write_transaction()
            .await
            .map_err(|_| reset_issue_error("begin"))?;
        let result = self
            .persist_reset_intent(&txn, normalized_email, token, event)
            .await;
        match result {
            Ok(PasswordResetRequestOutcome::Issued) => {
                txn.commit()
                    .await
                    .map_err(|_| reset_issue_error("commit"))?;
            }
            _ => {
                // An error here must not hide the original failed write.
                if txn.rollback().await.is_err() {
                    tracing::error!("failed to roll back password reset issuance");
                    if result.is_ok() {
                        return Err(reset_issue_error("rollback"));
                    }
                }
            }
        }
        result
    }
}
