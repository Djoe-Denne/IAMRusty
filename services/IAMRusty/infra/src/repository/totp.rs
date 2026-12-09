//! PostgreSQL writer authority for authenticator state and password session issuance.

use super::{
    authentication_session::lock_user,
    entity::{refresh_tokens, totp_credentials as credentials, users},
};
use crate::auth::totp::{TotpCipher, STEP_SECONDS};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use iam_domain::{
    entity::token::RefreshToken,
    port::totp::{
        PasswordFactorProof, TotpEnrollment, TotpError, TotpStatus, TotpStore, VerifiedTotpStep,
    },
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, QueryFilter, Set, Statement, TransactionTrait,
};
use std::{path::Path, sync::Arc};
use uuid::Uuid;

const ENROLLMENT_MINUTES: i64 = 10;
const ATTEMPT_WINDOW_SECONDS: i64 = 60;
const MAX_ATTEMPTS: i32 = 5;

/// All factor mutations serialize on the same account lock as password reset.
pub struct SeaOrmTotpStore {
    writer: Arc<DatabaseConnection>,
    cipher: Option<TotpCipher>,
}

impl SeaOrmTotpStore {
    /// Open the configured key once. No key disables enrollment, not enforcement.
    ///
    /// # Errors
    /// Rejects unreadable or invalid configured key files without exposing the path.
    pub fn new(
        writer: Arc<DatabaseConnection>,
        key_file: Option<&Path>,
    ) -> Result<Self, TotpError> {
        Ok(Self {
            writer,
            cipher: key_file.map(TotpCipher::from_mounted_file).transpose()?,
        })
    }

    fn cipher(&self) -> Result<&TotpCipher, TotpError> {
        self.cipher.as_ref().ok_or(TotpError::Unavailable)
    }

    async fn charge_login_attempt(
        &self,
        user_id: Uuid,
        expected_password_hash: &str,
        has_code: bool,
    ) -> Result<credentials::Model, TotpError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.password_hash.as_deref() != Some(expected_password_hash)
            || user.password_sign_in_disabled
            || user.username.is_none()
        {
            return Err(TotpError::InvalidProof);
        }
        self.charge_active_login_attempt(tx, user_id, has_code)
            .await
    }

    /// The caller holds the account lock and has checked its factor prerequisite.
    /// Commit the debit before checking the submitted code.
    pub(crate) async fn charge_active_login_attempt(
        &self,
        tx: DatabaseTransaction,
        user_id: Uuid,
        has_code: bool,
    ) -> Result<credentials::Model, TotpError> {
        let row = active(user_id)
            .one(&tx)
            .await
            .map_err(storage_error)?
            .ok_or(TotpError::InvalidProof)?;
        self.cipher()?;
        if !has_code {
            return Err(TotpError::Required);
        }
        let now = Utc::now();
        let (start, attempts) = row
            .login_window_started_at
            .filter(|stamp| {
                now.signed_duration_since(*stamp) < Duration::seconds(ATTEMPT_WINDOW_SECONDS)
            })
            .map_or((now, 0), |start| (start, row.login_attempts));
        if attempts >= MAX_ATTEMPTS {
            return Err(TotpError::Throttled);
        }
        credentials::ActiveModel {
            user_id: Set(user_id),
            login_window_started_at: Set(Some(start)),
            login_attempts: Set(attempts + 1),
            ..Default::default()
        }
        .update(&tx)
        .await
        .map_err(storage_error)?;
        // Keep the debit even if the candidate code turns out to be wrong.
        tx.commit().await.map_err(storage_error)?;
        Ok(row)
    }

    /// Reuse only after the caller has charged the appropriate bounded attempt
    /// and established its own password/provider authority. Does not consume.
    pub(crate) fn verify_totp_step(
        &self,
        user_id: Uuid,
        row: &credentials::Model,
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<VerifiedTotpStep, TotpError> {
        let matched = self.cipher()?.verify(
            user_id,
            row.enrollment_id,
            &row.sealed_seed,
            code,
            step(now),
            row.last_used_step,
        )?;
        Ok(VerifiedTotpStep {
            enrollment_id: row.enrollment_id,
            step: matched,
        })
    }
}

fn storage_error(_: DbErr) -> TotpError {
    TotpError::Unavailable
}

pub(super) fn active(user_id: Uuid) -> sea_orm::Select<credentials::Entity> {
    credentials::Entity::find_by_id(user_id).filter(credentials::Column::LastUsedStep.is_not_null())
}

const fn step(now: DateTime<Utc>) -> i64 {
    now.timestamp().div_euclid(STEP_SECONDS)
}

/// Caller must already hold the owner's user-row lock and recheck its typed
/// authentication context. Step consumption and session insertion must share
/// this transaction; a verified step is not independent account authority.
pub(crate) async fn consume_totp_step(
    tx: &DatabaseTransaction,
    user_id: Uuid,
    proof: VerifiedTotpStep,
    now: DateTime<Utc>,
) -> Result<(), TotpError> {
    let row = active(user_id)
        .one(tx)
        .await
        .map_err(storage_error)?
        .ok_or(TotpError::InvalidProof)?;
    if row.enrollment_id != proof.enrollment_id
        || row.last_used_step.is_none_or(|used| used >= proof.step)
        || !(step(now) - 1..=step(now)).contains(&proof.step)
    {
        return Err(TotpError::InvalidProof);
    }
    credentials::ActiveModel {
        user_id: Set(user_id),
        last_used_step: Set(Some(proof.step)),
        ..Default::default()
    }
    .update(tx)
    .await
    .map_err(storage_error)?;
    Ok(())
}

#[async_trait]
impl TotpStore for SeaOrmTotpStore {
    async fn status(&self, user_id: Uuid) -> Result<TotpStatus, TotpError> {
        let row = self
            .writer
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT factor.last_used_step IS NOT NULL AS enabled, \
                 account.password_hash IS NOT NULL AND account.username IS NOT NULL AS eligible \
                 FROM users AS account LEFT JOIN totp_credentials AS factor \
                 ON account.id = factor.user_id WHERE account.id = $1",
                [user_id.into()],
            ))
            .await
            .map_err(storage_error)?
            .ok_or(TotpError::Unavailable)?;
        let enabled: bool = row.try_get("", "enabled").map_err(storage_error)?;
        let eligible: bool = row.try_get("", "eligible").map_err(storage_error)?;
        Ok(TotpStatus {
            enabled,
            enrollment_available: eligible && !enabled && self.cipher.is_some(),
        })
    }

    async fn begin(&self, user_id: Uuid) -> Result<TotpEnrollment, TotpError> {
        let cipher = self.cipher()?;
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.password_hash.is_none() || user.username.is_none() {
            return Err(TotpError::Conflict);
        }
        let pending = credentials::Entity::find_by_id(user_id)
            .one(&tx)
            .await
            .map_err(storage_error)?;
        if pending
            .as_ref()
            .is_some_and(|row| row.last_used_step.is_some())
        {
            return Err(TotpError::Conflict);
        }
        let id = Uuid::new_v4();
        let (otpauth_uri, sealed_seed) = cipher.provision(user_id, id)?;
        let record = credentials::ActiveModel {
            user_id: Set(user_id),
            enrollment_id: Set(id),
            sealed_seed: Set(sealed_seed),
            expires_at: Set(Utc::now() + Duration::minutes(ENROLLMENT_MINUTES)),
            last_used_step: Set(None),
            login_window_started_at: Set(None),
            login_attempts: Set(0),
        };
        if pending.is_some() {
            record.update(&tx).await.map_err(storage_error)?;
        } else {
            record.insert(&tx).await.map_err(storage_error)?;
        }
        tx.commit().await.map_err(storage_error)?;
        Ok(TotpEnrollment { id, otpauth_uri })
    }

    async fn confirm(
        &self,
        user_id: Uuid,
        enrollment_id: Uuid,
        expected_password_hash: &str,
        code: &str,
    ) -> Result<(), TotpError> {
        let cipher = self.cipher()?;
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.password_hash.as_deref() != Some(expected_password_hash) || user.username.is_none()
        {
            return Err(TotpError::InvalidProof);
        }
        let now = Utc::now();
        let pending = credentials::Entity::find_by_id(user_id)
            .filter(credentials::Column::EnrollmentId.eq(enrollment_id))
            .filter(credentials::Column::LastUsedStep.is_null())
            .filter(credentials::Column::ExpiresAt.gt(now))
            .one(&tx)
            .await
            .map_err(storage_error)?
            .ok_or(TotpError::NotFound)?;
        let matched = cipher.verify(
            user_id,
            enrollment_id,
            &pending.sealed_seed,
            code,
            step(now),
            None,
        )?;
        credentials::ActiveModel {
            user_id: Set(user_id),
            last_used_step: Set(Some(matched)),
            ..Default::default()
        }
        .update(&tx)
        .await
        .map_err(storage_error)?;
        tx.commit().await.map_err(storage_error)
    }

    async fn cancel(&self, user_id: Uuid, enrollment_id: Uuid) -> Result<(), TotpError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        lock_user(&tx, user_id).await.map_err(storage_error)?;
        let result = credentials::Entity::delete_by_id(user_id)
            .filter(credentials::Column::EnrollmentId.eq(enrollment_id))
            .filter(credentials::Column::LastUsedStep.is_null())
            .exec(&tx)
            .await
            .map_err(storage_error)?;
        if result.rows_affected != 1 {
            return Err(TotpError::NotFound);
        }
        tx.commit().await.map_err(storage_error)
    }

    async fn verify_login(
        &self,
        user_id: Uuid,
        expected_password_hash: &str,
        code: Option<&str>,
    ) -> Result<PasswordFactorProof, TotpError> {
        if active(user_id)
            .one(&*self.writer)
            .await
            .map_err(storage_error)?
            .is_none()
        {
            return Ok(PasswordFactorProof::NotEnrolled);
        }
        let row = self
            .charge_login_attempt(user_id, expected_password_hash, code.is_some())
            .await?;
        let verified =
            self.verify_totp_step(user_id, &row, code.ok_or(TotpError::Required)?, Utc::now())?;
        Ok(PasswordFactorProof::Verified {
            enrollment_id: verified.enrollment_id,
            step: verified.step,
        })
    }

    async fn issue_password_session(
        &self,
        token: &RefreshToken,
        expected_password_hash: &str,
        proof: PasswordFactorProof,
    ) -> Result<(), TotpError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, token.user_id).await.map_err(storage_error)?;
        let now = Utc::now();
        if user.password_hash.as_deref() != Some(expected_password_hash)
            || user.password_sign_in_disabled
            || user.username.is_none()
            || super::authentication_session::read_epoch(&user.auth_epoch).map_err(storage_error)?
                != token.auth_epoch
            || !token.is_valid
            || token.expires_at <= now
        {
            return Err(TotpError::InvalidProof);
        }
        match proof {
            PasswordFactorProof::NotEnrolled => {
                if active(token.user_id)
                    .one(&tx)
                    .await
                    .map_err(storage_error)?
                    .is_some()
                {
                    self.cipher()?;
                    return Err(TotpError::Required);
                }
            }
            PasswordFactorProof::Verified {
                enrollment_id,
                step,
            } => {
                consume_totp_step(
                    &tx,
                    token.user_id,
                    VerifiedTotpStep {
                        enrollment_id,
                        step,
                    },
                    now,
                )
                .await?;
            }
        }
        refresh_tokens::ActiveModel {
            id: Set(token.id),
            user_id: Set(token.user_id),
            token: Set(RefreshToken::hash_token(&token.token)),
            is_valid: Set(true),
            created_at: Set(token.created_at.into()),
            expires_at: Set(token.expires_at.into()),
            auth_epoch: Set(token.auth_epoch.to_string()),
        }
        .insert(&tx)
        .await
        .map_err(storage_error)?;
        if user.password_failure_count != 0 {
            users::ActiveModel {
                id: Set(user.id),
                password_failure_count: Set(0),
                ..Default::default()
            }
            .update(&tx)
            .await
            .map_err(storage_error)?;
        }
        tx.commit().await.map_err(storage_error)
    }
}

#[cfg(test)]
#[path = "totp_browser_tests.rs"]
mod browser_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::entity::users;
    use sea_orm::{DbBackend, MockDatabase};

    #[tokio::test]
    async fn password_session_rejects_stale_epoch_under_user_lock() {
        let user_id = Uuid::new_v4();
        let now = Utc::now();
        let user = users::Model {
            id: user_id,
            username: Some("registered".into()),
            avatar_url: None,
            password_hash: Some("current-password-proof".into()),
            auth_epoch: "1".into(),
            password_failure_count: 0,
            password_sign_in_disabled: false,
            created_at: now.naive_utc(),
            updated_at: now.naive_utc(),
        };
        let token = RefreshToken {
            id: Uuid::new_v4(),
            user_id,
            token: "unit-refresh".into(),
            is_valid: true,
            created_at: now,
            expires_at: now + Duration::minutes(15),
            auth_epoch: 0,
        };
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![user]])
                .append_query_results([Vec::<credentials::Model>::new()])
                .append_query_results([vec![refresh_tokens::Model {
                    id: token.id,
                    user_id,
                    token: RefreshToken::hash_token(&token.token),
                    is_valid: true,
                    created_at: token.created_at.into(),
                    expires_at: token.expires_at.into(),
                    auth_epoch: "0".into(),
                }]])
                .into_connection(),
        );
        let store = SeaOrmTotpStore::new(db.clone(), None).expect("unenrolled fixture");
        let result = store
            .issue_password_session(
                &token,
                "current-password-proof",
                PasswordFactorProof::NotEnrolled,
            )
            .await;
        assert!(matches!(result, Err(TotpError::InvalidProof)));
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("FOR UPDATE"));
        assert!(!log.contains("INSERT INTO"));
        assert!(log.contains("ROLLBACK"));
        assert!(!log.contains("COMMIT"));
    }
}
