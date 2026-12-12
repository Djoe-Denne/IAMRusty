//! PostgreSQL writer authority for authenticator state and password session issuance.

use super::{authentication_session::lock_user, entity::totp_credentials as credentials};
use crate::auth::totp::{TotpCipher, STEP_SECONDS};
use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, Utc};
use iam_domain::port::totp::{
    PasswordFactorProof, TotpEnrollment, TotpError, TotpStatus, TotpStore, VerifiedTotpStep,
};
use rand::RngCore;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, QueryFilter, Set, Statement, TransactionTrait,
};
use sha2::{Digest, Sha256};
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

    pub(super) fn cipher(&self) -> Result<&TotpCipher, TotpError> {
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

pub(super) const fn step(now: DateTime<Utc>) -> i64 {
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

/// Only the digest enters the database. The code is returned once after commit.
pub(super) async fn rotate_recovery(
    tx: &DatabaseTransaction,
    user_id: Uuid,
    enrollment_id: Uuid,
) -> Result<String, TotpError> {
    let mut random = [0; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| TotpError::Unavailable)?;
    let code = URL_SAFE_NO_PAD.encode(random);
    let digest = Sha256::digest(code.as_bytes()).to_vec();
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iam_totp_recovery(user_id,enrollment_id,digest) VALUES ($1,$2,$3)
         ON CONFLICT (user_id) DO UPDATE SET enrollment_id=EXCLUDED.enrollment_id,digest=EXCLUDED.digest",
        [user_id.into(), enrollment_id.into(), digest.into()],
    )).await.map_err(storage_error)?;
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "DELETE FROM iam_totp_notices WHERE user_id=$1",
        [user_id.into()],
    ))
    .await
    .map_err(storage_error)?;
    Ok(code)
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
    ) -> Result<String, TotpError> {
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
        let recovery = rotate_recovery(&tx, user_id, enrollment_id).await?;
        tx.commit().await.map_err(storage_error)?;
        Ok(recovery)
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
}

#[cfg(test)]
#[path = "totp_browser_tests.rs"]
mod browser_tests;
