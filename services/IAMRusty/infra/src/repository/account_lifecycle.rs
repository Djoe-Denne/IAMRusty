//! PostgreSQL writer authority for IAM account lifecycle transitions (ADR 0425).

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, Utc};
use iam_domain::{
    entity::events::{
        AccountLifecycleChallengeRequestedEvent, UserDeletionCancelledEvent,
        UserDeletionPendingEvent, UserErasedEvent, UserReactivatedEvent, UserSuspendedEvent,
    },
    entity::user::AccountLifecycleStatus,
    port::account_lifecycle::{
        AccountLifecycleStore, AccountLifecycleStoreError, AccountLifecycleSummary,
        DueErasureAccount, IssuedFollowUpSession, IssuedLifecycleChallenge,
        LifecycleChallengePurpose, LifecycleProof, VerifiedFollowUpSession,
        FOLLOWUP_TOKEN_TTL_MINUTES, LIFECYCLE_CHALLENGE_TTL_MINUTES,
    },
};
use rand::RngCore;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, EntityTrait,
    FromQueryResult, Statement, TransactionTrait, Value,
};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

use super::{
    authentication_session::{lock_user, read_epoch},
    entity::users,
    totp::{active, consume_totp_step, SeaOrmTotpStore},
};
use crate::auth::PasswordService;

/// Writer store backing `STORY-015`, `STORY-016`, `STORY-017`, `STORY-018`, and `STORY-019`.
pub struct PostgresAccountLifecycleStore {
    writer: Arc<DatabaseConnection>,
    password_service: Arc<PasswordService>,
    totp_store: Arc<SeaOrmTotpStore>,
    delivery: Option<delivery_envelope::SealingKey>,
}

impl PostgresAccountLifecycleStore {
    #[must_use]
    pub const fn new(
        writer: Arc<DatabaseConnection>,
        password_service: Arc<PasswordService>,
        totp_store: Arc<SeaOrmTotpStore>,
        delivery: Option<delivery_envelope::SealingKey>,
    ) -> Self {
        Self {
            writer,
            password_service,
            totp_store,
            delivery,
        }
    }
}

fn stmt(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn unavailable<E: std::fmt::Display>(err: E) -> AccountLifecycleStoreError {
    tracing::warn!(error = %err, "IAM account lifecycle storage error");
    AccountLifecycleStoreError::Unavailable
}

fn sha256_hex(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

fn random_token() -> Result<String, AccountLifecycleStoreError> {
    let mut bytes = [0_u8; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn random_six_digit_code() -> Result<String, AccountLifecycleStoreError> {
    let mut bytes = [0_u8; 4];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
    let value = u32::from_be_bytes(bytes) % 1_000_000;
    Ok(format!("{value:06}"))
}

fn next_epoch(raw: &str) -> Result<String, AccountLifecycleStoreError> {
    let current = read_epoch(raw).map_err(|_| AccountLifecycleStoreError::Unavailable)?;
    current
        .checked_add(1)
        .map(|v| v.to_string())
        .ok_or(AccountLifecycleStoreError::Unavailable)
}

fn summary_from_model(
    model: &users::Model,
    grace_days: u32,
) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
    let status = AccountLifecycleStatus::from_str(&model.lifecycle_status)
        .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
    Ok(AccountLifecycleSummary {
        user_id: model.id,
        status,
        suspended_at: model.suspended_at.map(|d| d.with_timezone(&Utc)),
        deletion_requested_at: model.deletion_requested_at.map(|d| d.with_timezone(&Utc)),
        erasure_due_at: model.erasure_due_at.map(|d| d.with_timezone(&Utc)),
        erased_at: model.erased_at.map(|d| d.with_timezone(&Utc)),
        deletion_grace_days: grace_days,
    })
}

async fn terminate_active_sessions(
    tx: &DatabaseTransaction,
    user_id: Uuid,
) -> Result<(), AccountLifecycleStoreError> {
    // Keep tombstone rows in iam_browser_states (terminated = TRUE) so ext-authz
    // classifies revoked sessions as 403 Revoked rather than 503 NotVisible.
    tx.execute_raw(stmt(
        "UPDATE public.iam_browser_states SET terminated = TRUE WHERE user_id = $1 AND NOT terminated",
        vec![user_id.into()],
    ))
    .await
    .map_err(unavailable)?;
    tx.execute_raw(stmt(
        "DELETE FROM public.refresh_tokens WHERE user_id = $1",
        vec![user_id.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

#[derive(FromQueryResult)]
struct EmailUserRow {
    user_id: Uuid,
    email: String,
    is_verified: bool,
}

async fn lookup_verified_email_user<C: ConnectionTrait>(
    conn: &C,
    email: &str,
) -> Result<Option<EmailUserRow>, AccountLifecycleStoreError> {
    EmailUserRow::find_by_statement(stmt(
        "SELECT user_id, email, is_verified FROM public.user_emails WHERE LOWER(email) = LOWER($1) LIMIT 1",
        vec![email.trim().to_owned().into()],
    ))
    .one(conn)
    .await
    .map_err(unavailable)
}

#[derive(FromQueryResult)]
struct LifecycleAuthUserRow {
    id: Uuid,
    password_hash: Option<String>,
    password_sign_in_disabled: bool,
    lifecycle_status: String,
    erasure_due_at: Option<DateTime<Utc>>,
    erasure_claimed_at: Option<DateTime<Utc>>,
}

#[derive(FromQueryResult)]
struct ChallengeRow {
    id: Uuid,
    code_digest: String,
    failed_attempts: i32,
}

const MAX_CHALLENGE_FAILED_ATTEMPTS: i32 = 5;
const PASSWORD_FAILURE_LIMIT: i32 = 10;

async fn record_lifecycle_password_mismatch(
    writer: &DatabaseConnection,
    user_id: Uuid,
    expected_hash: &str,
) -> Result<(), AccountLifecycleStoreError> {
    let tx = writer.begin().await.map_err(unavailable)?;
    let user = lock_user(&tx, user_id).await.map_err(unavailable)?;
    if user.password_sign_in_disabled || user.password_hash.as_deref() != Some(expected_hash) {
        return Ok(());
    }
    let next_count = user
        .password_failure_count
        .saturating_add(1)
        .min(PASSWORD_FAILURE_LIMIT);
    let disabled = next_count == PASSWORD_FAILURE_LIMIT;
    tx.execute_raw(stmt(
        "UPDATE public.users
         SET password_failure_count = $2, password_sign_in_disabled = $3, updated_at = NOW()
         WHERE id = $1",
        vec![user_id.into(), next_count.into(), disabled.into()],
    ))
    .await
    .map_err(unavailable)?;
    tx.commit().await.map_err(unavailable)
}

async fn has_unclaimed_grace_window<C: ConnectionTrait>(
    conn: &C,
    user_id: Uuid,
) -> Result<bool, AccountLifecycleStoreError> {
    let row = conn
        .query_one_raw(stmt(
            "SELECT 1 FROM public.users
             WHERE id = $1 AND lifecycle_status = 'pending_deletion'
               AND erasure_due_at > NOW() AND erasure_claimed_at IS NULL",
            vec![user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
    Ok(row.is_some())
}

#[derive(FromQueryResult)]
struct FollowUpTokenRow {
    user_id: Uuid,
    deletion_requested_at: Option<DateTime<Utc>>,
    erasure_due_at: Option<DateTime<Utc>>,
}

#[derive(FromQueryResult)]
struct DueRow {
    id: Uuid,
    erasure_due_at: DateTime<Utc>,
}

const ERASURE_DELETE_STATEMENTS: &[&str] = &[
    "DELETE FROM public.iam_deletion_followup_tokens WHERE user_id = $1",
    "DELETE FROM public.iam_lifecycle_challenges WHERE user_id = $1",
    "DELETE FROM public.password_reset_delivery_events WHERE normalized_email IN (SELECT LOWER(email) FROM public.user_emails WHERE user_id = $1)",
    "DELETE FROM public.password_reset_email_cooldowns WHERE normalized_email IN (SELECT LOWER(email) FROM public.user_emails WHERE user_id = $1)",
    "DELETE FROM public.user_email_verification WHERE LOWER(email) IN (SELECT LOWER(email) FROM public.user_emails WHERE user_id = $1)",
    "DELETE FROM public.profile_email_verifications WHERE user_id = $1",
    "DELETE FROM public.iam_browser_registrations WHERE reference_hash IN (SELECT reference_hash FROM public.iam_browser_states WHERE user_id = $1)",
    "DELETE FROM public.iam_browser_signup_transactions WHERE reference_hash IN (SELECT reference_hash FROM public.iam_browser_states WHERE user_id = $1)",
    "DELETE FROM public.iam_browser_work_attempts WHERE reference_hash IN (SELECT reference_hash FROM public.iam_browser_states WHERE user_id = $1)",
    "DELETE FROM public.iam_browser_link_attempts WHERE user_id = $1",
    "DELETE FROM public.iam_authenticator_changes WHERE user_id = $1",
    "DELETE FROM public.iam_totp_recovery WHERE user_id = $1",
    "DELETE FROM public.iam_totp_notices WHERE user_id = $1",
    "DELETE FROM public.totp_credentials WHERE user_id = $1",
    "DELETE FROM public.iam_browser_states WHERE user_id = $1",
    "DELETE FROM public.refresh_tokens WHERE user_id = $1",
    "DELETE FROM public.user_emails WHERE user_id = $1",
    "DELETE FROM public.provider_tokens WHERE user_id = $1",
    "DELETE FROM public.identities WHERE user_id = $1",
    "DELETE FROM public.password_reset_tokens WHERE user_id = $1",
    "DELETE FROM public.oauth_transactions WHERE target_user_id = $1",
];

impl PostgresAccountLifecycleStore {
    async fn equalize_password_miss(&self, proof: &LifecycleProof<'_>) {
        if let LifecycleProof::Password { password, .. } = proof {
            self.password_service
                .equalize_missing_password_timing(password)
                .await;
        }
    }

    async fn verify_proof(
        &self,
        expected_status: AccountLifecycleStatus,
        purpose: LifecycleChallengePurpose,
        proof: LifecycleProof<'_>,
    ) -> Result<Uuid, AccountLifecycleStoreError> {
        let email = match &proof {
            LifecycleProof::Password { email, .. } | LifecycleProof::EmailCode { email, .. } => {
                *email
            }
        };
        let Some(email_row) = lookup_verified_email_user(self.writer.as_ref(), email).await? else {
            self.equalize_password_miss(&proof).await;
            return Err(AccountLifecycleStoreError::InvalidCredentials);
        };
        if !email_row.is_verified {
            self.equalize_password_miss(&proof).await;
            return Err(AccountLifecycleStoreError::InvalidCredentials);
        }
        let Some(user) = LifecycleAuthUserRow::find_by_statement(stmt(
            "SELECT id, password_hash, password_sign_in_disabled, lifecycle_status,
                    erasure_due_at, erasure_claimed_at
             FROM public.users WHERE id = $1",
            vec![email_row.user_id.into()],
        ))
        .one(self.writer.as_ref())
        .await
        .map_err(unavailable)?
        else {
            self.equalize_password_miss(&proof).await;
            return Err(AccountLifecycleStoreError::InvalidCredentials);
        };
        let grace_valid = expected_status != AccountLifecycleStatus::PendingDeletion
            || (user.erasure_claimed_at.is_none()
                && user.erasure_due_at.is_some_and(|due| due > Utc::now()));
        if user.lifecycle_status != expected_status.as_str() || !grace_valid {
            self.equalize_password_miss(&proof).await;
            return Err(AccountLifecycleStoreError::InvalidCredentials);
        }
        let user_id = user.id;
        self.verify_primary_factor(&user, purpose, &proof).await?;
        drop(user);
        let totp_code = match proof {
            LifecycleProof::Password { totp_code, .. }
            | LifecycleProof::EmailCode { totp_code, .. } => totp_code,
        };
        self.verify_optional_totp(user_id, totp_code).await?;
        Ok(user_id)
    }

    async fn verify_primary_factor(
        &self,
        user: &LifecycleAuthUserRow,
        purpose: LifecycleChallengePurpose,
        proof: &LifecycleProof<'_>,
    ) -> Result<(), AccountLifecycleStoreError> {
        match proof {
            LifecycleProof::Password { password, .. } => {
                let Some(hash) = user
                    .password_hash
                    .as_deref()
                    .filter(|_| !user.password_sign_in_disabled)
                else {
                    self.equalize_password_miss(proof).await;
                    return Err(AccountLifecycleStoreError::InvalidCredentials);
                };
                let ok = self
                    .password_service
                    .verify_password(user.id, password, hash)
                    .await
                    .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
                if !ok {
                    let _ = record_lifecycle_password_mismatch(&self.writer, user.id, hash).await;
                    return Err(AccountLifecycleStoreError::InvalidCredentials);
                }
                Ok(())
            }
            LifecycleProof::EmailCode { code, .. } => {
                if user.password_hash.is_some() {
                    return Err(AccountLifecycleStoreError::InvalidCredentials);
                }
                let tx = self.writer.begin().await.map_err(unavailable)?;
                let found = ChallengeRow::find_by_statement(stmt(
                    "SELECT id, code_digest, failed_attempts
                     FROM public.iam_lifecycle_challenges
                     WHERE user_id = $1 AND purpose = $2
                       AND consumed_at IS NULL AND expires_at > NOW()
                     ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
                    vec![user.id.into(), purpose.as_str().into()],
                ))
                .one(&tx)
                .await
                .map_err(unavailable)?;
                let Some(challenge) = found else {
                    return Err(AccountLifecycleStoreError::InvalidCredentials);
                };
                let submitted = sha256_hex(code.trim());
                let matched = challenge.failed_attempts < MAX_CHALLENGE_FAILED_ATTEMPTS
                    && aws_lc_rs::constant_time::verify_slices_are_equal(
                        challenge.code_digest.as_bytes(),
                        submitted.as_bytes(),
                    )
                    .is_ok();
                if !matched {
                    let next_attempts = challenge.failed_attempts.saturating_add(1);
                    let exhaust = next_attempts >= MAX_CHALLENGE_FAILED_ATTEMPTS;
                    tx.execute_raw(stmt(
                        "UPDATE public.iam_lifecycle_challenges
                         SET failed_attempts = $2,
                             consumed_at = CASE WHEN $3 THEN NOW() ELSE consumed_at END
                         WHERE id = $1",
                        vec![challenge.id.into(), next_attempts.into(), exhaust.into()],
                    ))
                    .await
                    .map_err(unavailable)?;
                    tx.commit().await.map_err(unavailable)?;
                    return Err(AccountLifecycleStoreError::InvalidCredentials);
                }
                tx.execute_raw(stmt(
                    "UPDATE public.iam_lifecycle_challenges SET consumed_at = NOW() WHERE id = $1",
                    vec![challenge.id.into()],
                ))
                .await
                .map_err(unavailable)?;
                tx.commit().await.map_err(unavailable)
            }
        }
    }

    async fn verify_optional_totp(
        &self,
        user_id: Uuid,
        totp_code: Option<&str>,
    ) -> Result<(), AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let has_totp = active(user_id)
            .one(&tx)
            .await
            .map_err(unavailable)?
            .is_some();
        if !has_totp {
            tx.commit().await.map_err(unavailable)?;
            return Ok(());
        }
        let code = totp_code.ok_or(AccountLifecycleStoreError::InvalidCredentials)?;
        let attempt = self
            .totp_store
            .charge_active_login_attempt(tx, user_id, !code.trim().is_empty())
            .await
            .map_err(|_| AccountLifecycleStoreError::InvalidCredentials)?;
        let verified = self
            .totp_store
            .verify_totp_step(user_id, &attempt, code.trim(), Utc::now())
            .map_err(|_| AccountLifecycleStoreError::InvalidCredentials)?;
        let tx = self.writer.begin().await.map_err(unavailable)?;
        consume_totp_step(&tx, user_id, verified, Utc::now())
            .await
            .map_err(|_| AccountLifecycleStoreError::InvalidCredentials)?;
        tx.commit().await.map_err(unavailable)
    }
}

#[async_trait]
impl AccountLifecycleStore for PostgresAccountLifecycleStore {
    async fn get_summary(
        &self,
        user_id: Uuid,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
        let user = users::Entity::find_by_id(user_id)
            .one(self.writer.as_ref())
            .await
            .map_err(unavailable)?
            .ok_or(AccountLifecycleStoreError::NotFound)?;
        summary_from_model(&user, grace_days)
    }

    async fn suspend_account(
        &self,
        user_id: Uuid,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, user_id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => AccountLifecycleStoreError::NotFound,
            _ => AccountLifecycleStoreError::Unavailable,
        })?;
        if user.lifecycle_status != AccountLifecycleStatus::Active.as_str() {
            return Err(AccountLifecycleStoreError::InvalidState);
        }
        let now = Utc::now();
        let epoch = next_epoch(&user.auth_epoch)?;
        tx.execute_raw(stmt(
            "UPDATE public.users
             SET lifecycle_status = 'suspended', suspended_at = $2,
                 auth_epoch = $3, updated_at = NOW()
             WHERE id = $1",
            vec![user_id.into(), now.into(), epoch.into()],
        ))
        .await
        .map_err(unavailable)?;
        terminate_active_sessions(&tx, user_id).await?;
        let event = UserSuspendedEvent::new(user_id, issuer.to_owned(), now);
        OutboxRecorder
            .record(&tx, &event)
            .await
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(AccountLifecycleSummary {
            user_id,
            status: AccountLifecycleStatus::Suspended,
            suspended_at: Some(now),
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            deletion_grace_days: grace_days,
        })
    }

    async fn request_deletion(
        &self,
        user_id: Uuid,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, user_id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => AccountLifecycleStoreError::NotFound,
            _ => AccountLifecycleStoreError::Unavailable,
        })?;
        if user.lifecycle_status != AccountLifecycleStatus::Active.as_str() {
            return Err(AccountLifecycleStoreError::InvalidState);
        }
        let now = Utc::now();
        let due = now + Duration::days(i64::from(grace_days));
        let epoch = next_epoch(&user.auth_epoch)?;
        tx.execute_raw(stmt(
            "UPDATE public.users
             SET lifecycle_status = 'pending_deletion', deletion_requested_at = $2,
                 erasure_due_at = $3, suspended_at = NULL, auth_epoch = $4, updated_at = NOW()
             WHERE id = $1",
            vec![user_id.into(), now.into(), due.into(), epoch.into()],
        ))
        .await
        .map_err(unavailable)?;
        terminate_active_sessions(&tx, user_id).await?;
        let event = UserDeletionPendingEvent::new(user_id, issuer.to_owned(), now, due);
        OutboxRecorder
            .record(&tx, &event)
            .await
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(AccountLifecycleSummary {
            user_id,
            status: AccountLifecycleStatus::PendingDeletion,
            suspended_at: None,
            deletion_requested_at: Some(now),
            erasure_due_at: Some(due),
            erased_at: None,
            deletion_grace_days: grace_days,
        })
    }

    async fn issue_challenge(
        &self,
        email: &str,
        purpose: LifecycleChallengePurpose,
    ) -> Result<Option<IssuedLifecycleChallenge>, AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let Some(row) = lookup_verified_email_user(&tx, email).await? else {
            return Ok(None);
        };
        if !row.is_verified {
            return Ok(None);
        }
        let user = lock_user(&tx, row.user_id).await.map_err(unavailable)?;
        if user.password_hash.is_some() {
            return Ok(None);
        }
        let expected = match purpose {
            LifecycleChallengePurpose::Reactivate => AccountLifecycleStatus::Suspended,
            LifecycleChallengePurpose::FollowUp => AccountLifecycleStatus::PendingDeletion,
        };
        if user.lifecycle_status != expected.as_str() {
            return Ok(None);
        }
        if purpose == LifecycleChallengePurpose::FollowUp
            && !has_unclaimed_grace_window(&tx, user.id).await?
        {
            return Ok(None);
        }
        let recent = tx
            .query_one_raw(stmt(
                "SELECT 1 FROM public.iam_lifecycle_challenges
                 WHERE user_id = $1 AND purpose = $2
                   AND created_at > NOW() - INTERVAL '60 seconds'
                 LIMIT 1",
                vec![user.id.into(), purpose.as_str().into()],
            ))
            .await
            .map_err(unavailable)?;
        if recent.is_some() {
            return Ok(None);
        }
        tx.execute_raw(stmt(
            "UPDATE public.iam_lifecycle_challenges
             SET consumed_at = NOW()
             WHERE user_id = $1 AND purpose = $2 AND consumed_at IS NULL",
            vec![user.id.into(), purpose.as_str().into()],
        ))
        .await
        .map_err(unavailable)?;
        let code = random_six_digit_code()?;
        let expires_at = Utc::now() + Duration::minutes(LIFECYCLE_CHALLENGE_TTL_MINUTES);
        tx.execute_raw(stmt(
            "INSERT INTO public.iam_lifecycle_challenges (id, user_id, purpose, code_digest, expires_at)
             VALUES ($1, $2, $3, $4, $5)",
            vec![
                Uuid::new_v4().into(),
                user.id.into(),
                purpose.as_str().into(),
                sha256_hex(&code).into(),
                expires_at.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        if let Some(key) = &self.delivery {
            let event = AccountLifecycleChallengeRequestedEvent::new(
                user.id,
                row.email.clone(),
                purpose.as_str().to_owned(),
                &code,
                expires_at,
                key,
            )
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
            OutboxRecorder
                .record(&tx, &event)
                .await
                .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(Some(IssuedLifecycleChallenge {
            user_id: user.id,
            email: row.email,
            code,
            expires_at,
        }))
    }

    async fn reactivate_suspended(
        &self,
        proof: LifecycleProof<'_>,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
        let user_id = self
            .verify_proof(
                AccountLifecycleStatus::Suspended,
                LifecycleChallengePurpose::Reactivate,
                proof,
            )
            .await?;
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, user_id).await.map_err(unavailable)?;
        if user.lifecycle_status != AccountLifecycleStatus::Suspended.as_str() {
            return Err(AccountLifecycleStoreError::InvalidState);
        }
        let now = Utc::now();
        tx.execute_raw(stmt(
            "UPDATE public.users
             SET lifecycle_status = 'active', suspended_at = NULL, updated_at = NOW()
             WHERE id = $1",
            vec![user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = UserReactivatedEvent::new(user_id, issuer.to_owned(), now);
        OutboxRecorder
            .record(&tx, &event)
            .await
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(AccountLifecycleSummary {
            user_id,
            status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            deletion_grace_days: grace_days,
        })
    }

    async fn authenticate_followup(
        &self,
        proof: LifecycleProof<'_>,
    ) -> Result<IssuedFollowUpSession, AccountLifecycleStoreError> {
        let user_id = self
            .verify_proof(
                AccountLifecycleStatus::PendingDeletion,
                LifecycleChallengePurpose::FollowUp,
                proof,
            )
            .await?;
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, user_id).await.map_err(unavailable)?;
        if user.lifecycle_status != AccountLifecycleStatus::PendingDeletion.as_str()
            || !has_unclaimed_grace_window(&tx, user_id).await?
        {
            return Err(AccountLifecycleStoreError::InvalidCredentials);
        }
        let deletion_requested_at = user
            .deletion_requested_at
            .map(|d| d.with_timezone(&Utc))
            .ok_or(AccountLifecycleStoreError::Unavailable)?;
        let erasure_due_at = user
            .erasure_due_at
            .map(|d| d.with_timezone(&Utc))
            .ok_or(AccountLifecycleStoreError::Unavailable)?;
        let token = random_token()?;
        let expires_at = Utc::now() + Duration::minutes(FOLLOWUP_TOKEN_TTL_MINUTES);
        tx.execute_raw(stmt(
            "INSERT INTO public.iam_deletion_followup_tokens (token_digest, user_id, expires_at)
             VALUES ($1, $2, $3)",
            vec![sha256_hex(&token).into(), user_id.into(), expires_at.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(IssuedFollowUpSession {
            user_id,
            token,
            expires_at,
            deletion_requested_at,
            erasure_due_at,
        })
    }

    async fn verify_followup_token(
        &self,
        token: &str,
    ) -> Result<VerifiedFollowUpSession, AccountLifecycleStoreError> {
        let trimmed = token.trim();
        if trimmed.len() < 32 {
            return Err(AccountLifecycleStoreError::InvalidFollowUpToken);
        }
        let row = FollowUpTokenRow::find_by_statement(stmt(
            "SELECT u.id AS user_id, u.deletion_requested_at, u.erasure_due_at
             FROM public.iam_deletion_followup_tokens t
             JOIN public.users u ON u.id = t.user_id
             WHERE t.token_digest = $1 AND t.revoked_at IS NULL
               AND t.expires_at > NOW()
               AND u.lifecycle_status = 'pending_deletion'
               AND u.erasure_due_at > NOW()
               AND u.erasure_claimed_at IS NULL",
            vec![sha256_hex(trimmed).into()],
        ))
        .one(self.writer.as_ref())
        .await
        .map_err(unavailable)?
        .ok_or(AccountLifecycleStoreError::InvalidFollowUpToken)?;
        Ok(VerifiedFollowUpSession {
            user_id: row.user_id,
            deletion_requested_at: row
                .deletion_requested_at
                .ok_or(AccountLifecycleStoreError::Unavailable)?,
            erasure_due_at: row
                .erasure_due_at
                .ok_or(AccountLifecycleStoreError::Unavailable)?,
        })
    }

    async fn revoke_followup_token(&self, token: &str) -> Result<(), AccountLifecycleStoreError> {
        let trimmed = token.trim();
        if trimmed.len() < 32 {
            return Ok(());
        }
        self.writer
            .execute_raw(stmt(
                "UPDATE public.iam_deletion_followup_tokens
                 SET revoked_at = NOW()
                 WHERE token_digest = $1 AND revoked_at IS NULL",
                vec![sha256_hex(trimmed).into()],
            ))
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn cancel_pending_deletion(
        &self,
        token: &str,
        issuer: &str,
        grace_days: u32,
    ) -> Result<AccountLifecycleSummary, AccountLifecycleStoreError> {
        let verified = self.verify_followup_token(token).await?;
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, verified.user_id)
            .await
            .map_err(unavailable)?;
        if user.lifecycle_status != AccountLifecycleStatus::PendingDeletion.as_str()
            || !has_unclaimed_grace_window(&tx, verified.user_id).await?
        {
            return Err(AccountLifecycleStoreError::InvalidState);
        }
        let now = Utc::now();
        tx.execute_raw(stmt(
            "UPDATE public.users
             SET lifecycle_status = 'active', deletion_requested_at = NULL,
                 erasure_due_at = NULL, erasure_claimed_at = NULL,
                 erasure_next_attempt_at = NULL, updated_at = NOW()
             WHERE id = $1",
            vec![verified.user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.execute_raw(stmt(
            "UPDATE public.iam_deletion_followup_tokens
             SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL",
            vec![verified.user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = UserDeletionCancelledEvent::new(verified.user_id, issuer.to_owned(), now);
        OutboxRecorder
            .record(&tx, &event)
            .await
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(AccountLifecycleSummary {
            user_id: verified.user_id,
            status: AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            deletion_grace_days: grace_days,
        })
    }

    async fn list_due_erasures(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<DueErasureAccount>, AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let rows = DueRow::find_by_statement(stmt(
            "WITH claimed AS (
                 SELECT id FROM public.users
                 WHERE lifecycle_status = 'pending_deletion'
                   AND erasure_due_at <= $1
                   AND (
                       (erasure_next_attempt_at IS NULL
                        AND (erasure_claimed_at IS NULL OR erasure_claimed_at <= $1 - INTERVAL '5 minutes'))
                       OR erasure_next_attempt_at <= $1
                   )
                 ORDER BY erasure_due_at ASC
                 LIMIT $2
                 FOR UPDATE SKIP LOCKED
             )
             UPDATE public.users u
             SET erasure_claimed_at = $1, erasure_next_attempt_at = NULL
             FROM claimed
             WHERE u.id = claimed.id
             RETURNING u.id, u.erasure_due_at",
            vec![now.into(), i64::from(limit.clamp(1, 100)).into()],
        ))
        .all(&tx)
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(rows
            .into_iter()
            .map(|r| DueErasureAccount {
                user_id: r.id,
                erasure_due_at: r.erasure_due_at,
            })
            .collect())
    }

    async fn defer_erasure(
        &self,
        user_id: Uuid,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), AccountLifecycleStoreError> {
        self.writer
            .execute_raw(stmt(
                "UPDATE public.users
                 SET erasure_claimed_at = COALESCE(erasure_claimed_at, NOW()),
                     erasure_next_attempt_at = $2
                 WHERE id = $1 AND lifecycle_status = 'pending_deletion'",
                vec![user_id.into(), next_attempt_at.into()],
            ))
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn finalize_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<DateTime<Utc>, AccountLifecycleStoreError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        let user = lock_user(&tx, user_id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => AccountLifecycleStoreError::NotFound,
            _ => AccountLifecycleStoreError::Unavailable,
        })?;
        if user.lifecycle_status != AccountLifecycleStatus::PendingDeletion.as_str() {
            return Err(AccountLifecycleStoreError::InvalidState);
        }
        let now = Utc::now();
        let epoch = next_epoch(&user.auth_epoch)?;
        for query in ERASURE_DELETE_STATEMENTS {
            tx.execute_raw(stmt(query, vec![user_id.into()]))
                .await
                .map_err(unavailable)?;
        }
        // S-11.5 GDPR retention: scrub already-published PII-bearing challenge outbox rows for this user.
        tx.execute_raw(stmt(
            "DELETE FROM public.rustycog_outbox_events
             WHERE aggregate_id = $1 AND status = 'published'
               AND event_type = 'account_lifecycle_challenge_requested'",
            vec![user_id.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.execute_raw(stmt(
            "UPDATE public.users
             SET username = NULL, avatar_url = NULL, password_hash = NULL,
                 lifecycle_status = 'erased', erased_at = $2,
                 suspended_at = NULL, erasure_claimed_at = NULL,
                 erasure_next_attempt_at = NULL, auth_epoch = $3,
                 password_failure_count = 0, password_sign_in_disabled = FALSE,
                 updated_at = NOW()
             WHERE id = $1",
            vec![user_id.into(), now.into(), epoch.into()],
        ))
        .await
        .map_err(unavailable)?;
        let event = UserErasedEvent::new(user_id, issuer.to_owned(), now);
        OutboxRecorder
            .record(&tx, &event)
            .await
            .map_err(|_| AccountLifecycleStoreError::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(now)
    }

    async fn purge_published_lifecycle_outbox(
        &self,
        now: DateTime<Utc>,
    ) -> Result<u64, AccountLifecycleStoreError> {
        let cutoff = now - Duration::hours(24);
        let res = self
            .writer
            .execute_raw(stmt(
                "DELETE FROM public.rustycog_outbox_events
                 WHERE status = 'published'
                   AND event_type = 'account_lifecycle_challenge_requested'
                   AND updated_at <= $1",
                vec![cutoff.into()],
            ))
            .await
            .map_err(unavailable)?;
        let _ = self
            .writer
            .execute_raw(stmt(
                "DELETE FROM public.iam_lifecycle_challenges WHERE expires_at <= $1",
                vec![cutoff.into()],
            ))
            .await;
        let _ = self
            .writer
            .execute_raw(stmt(
                "DELETE FROM public.iam_deletion_followup_tokens WHERE expires_at <= $1",
                vec![cutoff.into()],
            ))
            .await;
        Ok(res.rows_affected())
    }
}
