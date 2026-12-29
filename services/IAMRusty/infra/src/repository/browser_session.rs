//! Narrow PostgreSQL writer authority for ADR-0415 browser sessions.

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use browser_session_proof::{verify_browser_proof, BrowserProofContext, BrowserPublicKey};
use chrono::{DateTime, Duration, Utc};
use iam_application::usecase::work_connection::WorkConnectionCatalogue;
use iam_domain::{
    entity::provider::Provider,
    port::browser_session::{
        BrowserChallenge, BrowserFactorAttempt, BrowserGrant, BrowserOperation,
        BrowserPasswordOutcome, BrowserProviderResult, BrowserSessionError, BrowserSessionStore,
        EnterpriseSelection, EnterpriseStart,
    },
    service::password_authentication::PreparedPasswordAuthentication,
};
use rand::RngCore;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
    EntityTrait, FromQueryResult, QueryFilter, QuerySelect, Statement, TransactionTrait, Value,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

use super::{
    authentication_session::{lock_user, read_epoch},
    entity::{totp_credentials, user_emails, users},
    totp::SeaOrmTotpStore,
};
use iam_domain::port::totp::VerifiedTotpStep;

#[derive(FromQueryResult)]
struct StateRow {
    reference_hash: String,
    issuer: String,
    kind: String,
    public_jwk: String,
    user_id: Option<Uuid>,
    auth_epoch: Option<String>,
    expires_at: DateTime<Utc>,
    idle_expires_at: DateTime<Utc>,
    step_up_verified_at: Option<DateTime<Utc>>,
    terminated: bool,
    guided_existing: bool,
    work_bound: bool,
    login_generation: Option<String>,
}

#[derive(FromQueryResult)]
struct NonceRow {
    nonce_hash: String,
    method: String,
    uri: String,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

pub struct PostgresBrowserSessionStore {
    writer: Arc<DatabaseConnection>,
    issuer: String,
    origin: String,
    totp: Arc<SeaOrmTotpStore>,
    established: Option<established::EstablishedLifecycle>,
    work_connections: Option<Arc<WorkConnectionCatalogue>>,
}

fn unavailable(_: DbErr) -> BrowserSessionError {
    BrowserSessionError::Unavailable
}

pub(super) fn statement(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn random_reference() -> Result<String, BrowserSessionError> {
    let mut bytes = [0; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| BrowserSessionError::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn valid_reference(value: &str) -> bool {
    value.len() == 43
        && URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(bytes) == value)
}

impl PostgresBrowserSessionStore {
    #[must_use]
    pub const fn new(
        writer: Arc<DatabaseConnection>,
        issuer: String,
        origin: String,
        totp: Arc<SeaOrmTotpStore>,
    ) -> Self {
        Self {
            writer,
            issuer,
            origin,
            totp,
            established: None,
            work_connections: None,
        }
    }

    #[must_use]
    pub fn with_work_connections(mut self, catalogue: Arc<WorkConnectionCatalogue>) -> Self {
        self.work_connections = Some(catalogue);
        self
    }

    /// Use the same challenge generation and replay ledger as the edge worker.
    ///
    /// # Errors
    /// Returns a redacted error for invalid challenge or replay configuration.
    pub fn with_established_lifecycle(
        mut self,
        challenge_key: &str,
        generation: Uuid,
        replay_dsn: &str,
    ) -> Result<Self, &'static str> {
        self.established = Some(established::EstablishedLifecycle::configure(
            challenge_key,
            generation,
            replay_dsn,
        )?);
        Ok(self)
    }

    async fn transaction(&self) -> Result<DatabaseTransaction, BrowserSessionError> {
        let tx = self.writer.begin().await.map_err(unavailable)?;
        tx.execute_unprepared(
            "SET LOCAL statement_timeout = '2500ms'; SET LOCAL lock_timeout = '2000ms'",
        )
        .await
        .map_err(unavailable)?;
        Ok(tx)
    }

    async fn state(
        &self,
        tx: &DatabaseTransaction,
        reference_hash: &str,
        locked: bool,
    ) -> Result<StateRow, BrowserSessionError> {
        let sql = if locked {
            "SELECT * FROM iam_browser_states WHERE reference_hash=$1 AND issuer=$2 FOR UPDATE"
        } else {
            "SELECT * FROM iam_browser_states WHERE reference_hash=$1 AND issuer=$2"
        };
        StateRow::find_by_statement(statement(
            sql,
            vec![reference_hash.into(), self.issuer.clone().into()],
        ))
        .one(tx)
        .await
        .map_err(unavailable)?
        .ok_or(BrowserSessionError::SessionUnavailable)
    }

    fn check_state(
        &self,
        row: &StateRow,
        operation: BrowserOperation,
    ) -> Result<(), BrowserSessionError> {
        let now = Utc::now();
        if row.kind == "pending"
            && (row.work_bound != (operation == BrowserOperation::EnterpriseStart)
                || (row.login_generation.is_some()
                    && !matches!(
                        operation,
                        BrowserOperation::EnterpriseStart
                            | BrowserOperation::Password
                            | BrowserOperation::GithubStart
                    )))
        {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        if row.issuer != self.issuer
            || row.terminated
            || now >= row.expires_at
            || now >= row.idle_expires_at
        {
            return Err(if operation.uses_pending_reference() {
                BrowserSessionError::FlowUnavailable
            } else {
                BrowserSessionError::SessionUnavailable
            });
        }
        match (operation, row.kind.as_str()) {
            (
                BrowserOperation::Password
                | BrowserOperation::GithubStart
                | BrowserOperation::EnterpriseStart
                | BrowserOperation::Signup
                | BrowserOperation::EnterpriseSignupStart
                | BrowserOperation::GithubSignupStart,
                "pending",
            )
            | (BrowserOperation::SignupComplete, "signup_pending")
            | (
                BrowserOperation::GithubSignupComplete | BrowserOperation::GithubSignupConfirm,
                "github_signup_ready" | "github_signup_failed",
            )
            | (
                BrowserOperation::EnterpriseSignupComplete,
                "enterprise_signup_ready"
                | "enterprise_signup_preview"
                | "enterprise_signup_failed",
            )
            | (BrowserOperation::EnterpriseSignupConfirm, "enterprise_signup_preview")
            | (
                BrowserOperation::EnterpriseSignupCancel,
                "enterprise_signup_pending"
                | "enterprise_signup_ready"
                | "enterprise_signup_preview"
                | "enterprise_signup_failed",
            )
            | (BrowserOperation::Complete, "provider_ready" | "provider_failed")
            | (BrowserOperation::Mfa, "factor" | "provider_factor")
            | (
                BrowserOperation::Account
                | BrowserOperation::Authenticator
                | BrowserOperation::Renew
                | BrowserOperation::Logout
                | BrowserOperation::StepUp
                | BrowserOperation::GithubLinkStart
                | BrowserOperation::GithubLinkComplete
                | BrowserOperation::GithubLinkConfirm
                | BrowserOperation::EnterpriseLinkStart
                | BrowserOperation::EnterpriseLinkComplete
                | BrowserOperation::EnterpriseLinkConfirm
                | BrowserOperation::EnterpriseLinkCancel
                | BrowserOperation::EnterpriseTestStart,
                "session",
            ) => Ok(()),
            _ if operation.uses_pending_reference() => Err(BrowserSessionError::FlowUnavailable),
            _ => Err(BrowserSessionError::SessionUnavailable),
        }
    }

    async fn lock_session(
        &self,
        tx: &DatabaseTransaction,
        reference_hash: &str,
    ) -> Result<StateRow, BrowserSessionError> {
        let first = self.state(tx, reference_hash, false).await?;
        let id = first
            .user_id
            .ok_or(BrowserSessionError::SessionUnavailable)?;
        let user = lock_user(tx, id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => BrowserSessionError::SessionUnavailable,
            _ => BrowserSessionError::Unavailable,
        })?;
        let row = self.state(tx, reference_hash, true).await?;
        self.check_state(&row, BrowserOperation::Account)?;
        if row.user_id != Some(id)
            || row.auth_epoch.as_deref() != Some(user.auth_epoch.as_str())
            || user.username.is_none()
            || user.lifecycle_status != "active"
        {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        read_epoch(&user.auth_epoch).map_err(unavailable)?;
        Ok(row)
    }

    async fn locked_state(
        &self,
        tx: &DatabaseTransaction,
        reference_hash: &str,
        operation: BrowserOperation,
    ) -> Result<StateRow, BrowserSessionError> {
        match operation {
            BrowserOperation::Account
            | BrowserOperation::Authenticator
            | BrowserOperation::Renew
            | BrowserOperation::Logout
            | BrowserOperation::StepUp
            | BrowserOperation::GithubLinkStart
            | BrowserOperation::GithubLinkComplete
            | BrowserOperation::GithubLinkConfirm
            | BrowserOperation::EnterpriseLinkStart
            | BrowserOperation::EnterpriseLinkComplete
            | BrowserOperation::EnterpriseLinkConfirm
            | BrowserOperation::EnterpriseLinkCancel
            | BrowserOperation::EnterpriseTestStart => self.lock_session(tx, reference_hash).await,
            BrowserOperation::Mfa => self
                .lock_factor(tx, reference_hash)
                .await
                .map(|(row, _)| row),
            BrowserOperation::Password
            | BrowserOperation::GithubStart
            | BrowserOperation::EnterpriseStart
            | BrowserOperation::Signup
            | BrowserOperation::SignupComplete
            | BrowserOperation::GithubSignupStart
            | BrowserOperation::GithubSignupComplete
            | BrowserOperation::GithubSignupConfirm
            | BrowserOperation::EnterpriseSignupStart
            | BrowserOperation::EnterpriseSignupComplete
            | BrowserOperation::EnterpriseSignupConfirm
            | BrowserOperation::EnterpriseSignupCancel
            | BrowserOperation::Complete => {
                let row = self.state(tx, reference_hash, true).await?;
                self.check_state(&row, operation)?;
                if row.login_generation.is_some() && !row.work_bound {
                    self.lock_login_generation(tx, &row).await?;
                }
                Ok(row)
            }
        }
    }

    async fn cleanup(&self) -> Result<(), BrowserSessionError> {
        let tx = self.transaction().await?;
        // Cleanup never acquires an account lock after locking expired state.
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(4151205)")
            .await
            .map_err(unavailable)?;
        tx.execute_unprepared(
            "DELETE FROM iam_browser_challenges WHERE nonce_hash IN (
                SELECT nonce_hash FROM iam_browser_challenges
                WHERE expires_at <= CURRENT_TIMESTAMP LIMIT 256);
             DELETE FROM iam_browser_states WHERE reference_hash IN (
                 SELECT reference_hash FROM iam_browser_states
                 WHERE expires_at <= CURRENT_TIMESTAMP LIMIT 128);
             DELETE FROM iam_browser_registrations WHERE reference_hash IN (
                 SELECT r.reference_hash FROM iam_browser_registrations r
                 JOIN iam_browser_states s USING (reference_hash) WHERE s.terminated LIMIT 128);
             DELETE FROM iam_browser_link_attempts WHERE id IN (
                 SELECT id FROM iam_browser_link_attempts WHERE expires_at<=CURRENT_TIMESTAMP LIMIT 128);
             DELETE FROM iam_authenticator_changes WHERE user_id IN (
                 SELECT user_id FROM iam_authenticator_changes WHERE expires_at<=CURRENT_TIMESTAMP LIMIT 128)
                 AND expires_at<=CURRENT_TIMESTAMP",
        )
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn admission_limit(&self, tx: &DatabaseTransaction) -> Result<(), BrowserSessionError> {
        tx.execute_unprepared("SELECT pg_advisory_xact_lock(4151205)")
            .await
            .map_err(unavailable)?;
        let count = tx
            .query_one_raw(statement(
                "SELECT COUNT(*) AS count FROM iam_browser_challenges
             WHERE NOT consumed AND expires_at > $1",
                vec![Utc::now().into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(BrowserSessionError::Unavailable)?;
        let count: i64 = count.try_get("", "count").map_err(unavailable)?;
        if count >= 10_000 {
            return Err(BrowserSessionError::Throttled);
        }
        Ok(())
    }

    async fn create_flow(
        &self,
        tx: &DatabaseTransaction,
        public_jwk: Option<&str>,
    ) -> Result<(StateRow, String), BrowserSessionError> {
        let key = BrowserPublicKey::parse(public_jwk.ok_or(BrowserSessionError::InvalidRequest)?)
            .map_err(|_| BrowserSessionError::InvalidRequest)?;
        let count = tx
            .query_one_raw(statement(
                "SELECT COUNT(*) AS count FROM iam_browser_states
             WHERE kind IN ('pending', 'factor', 'provider_pending', 'provider_ready',
                             'provider_failed', 'provider_factor', 'signup_working', 'signup_pending',
                             'github_signup_pending','github_signup_ready','github_signup_failed',
                             'enterprise_signup_pending','enterprise_signup_ready',
                             'enterprise_signup_preview','enterprise_signup_failed') AND expires_at > $1",
                vec![Utc::now().into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(BrowserSessionError::Unavailable)?;
        let count: i64 = count.try_get("", "count").map_err(unavailable)?;
        if count >= 1000 {
            return Err(BrowserSessionError::Throttled);
        }
        let reference = random_reference()?;
        let now = Utc::now();
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_states
             (reference_hash,issuer,kind,public_jwk,created_at,expires_at,idle_expires_at)
             VALUES ($1,$2,'pending',$3,$4,$5,$5)",
            vec![
                hash(&reference).into(),
                self.issuer.clone().into(),
                key.to_json()
                    .map_err(|_| BrowserSessionError::Unavailable)?
                    .into(),
                now.into(),
                (now + Duration::minutes(10)).into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        Ok((self.state(tx, &hash(&reference), true).await?, reference))
    }

    async fn insert_challenge(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        operation: BrowserOperation,
        flow_reference: Option<String>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        let now = Utc::now();
        let count = tx
            .query_one_raw(statement(
                "SELECT COUNT(*) AS count FROM iam_browser_challenges
             WHERE reference_hash=$1 AND NOT consumed AND expires_at > $2",
                vec![row.reference_hash.clone().into(), now.into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(BrowserSessionError::Unavailable)?;
        let count: i64 = count.try_get("", "count").map_err(unavailable)?;
        if count >= 8 {
            return Err(BrowserSessionError::Throttled);
        }
        let nonce = random_reference()?;
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_challenges
             (nonce_hash,reference_hash,operation,issued_at,expires_at,method,uri)
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
            vec![
                hash(&nonce).into(),
                row.reference_hash.clone().into(),
                operation.name().into(),
                now.into(),
                (now + Duration::seconds(60)).into(),
                operation.method().into(),
                format!("{}/iam/api/browser/{}", self.origin, operation.route()).into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        let key = BrowserPublicKey::parse(&row.public_jwk)
            .map_err(|_| BrowserSessionError::Unavailable)?;
        Ok(BrowserChallenge {
            nonce,
            key_id: key
                .thumbprint()
                .map_err(|_| BrowserSessionError::Unavailable)?,
            server_time: now.timestamp(),
            flow_reference,
            new_generation: None,
        })
    }

    async fn start_flow(
        &self,
        tx: &DatabaseTransaction,
        reference: Option<&str>,
        public_jwk: Option<&str>,
        operation: BrowserOperation,
    ) -> Result<(StateRow, Option<String>), BrowserSessionError> {
        let mut guided_existing = false;
        let key = BrowserPublicKey::parse(public_jwk.ok_or(BrowserSessionError::InvalidRequest)?)
            .map_err(|_| BrowserSessionError::InvalidRequest)?;
        if let Some(reference) = reference {
            if !valid_reference(reference) {
                return Err(BrowserSessionError::InvalidRequest);
            }
            match self.state(tx, &hash(reference), true).await {
                Ok(old) => {
                    if old.work_bound && old.login_generation.is_some() {
                        return Err(BrowserSessionError::FlowUnavailable);
                    }
                    guided_existing |= old.guided_existing;
                    let old_key = BrowserPublicKey::parse(&old.public_jwk)
                        .map_err(|_| BrowserSessionError::Unavailable)?;
                    if key == old_key {
                        // A retry never extends the original flow or revives consumption.
                        self.check_state(&old, operation)?;
                        return Ok((self.restrict_flow(tx, old, guided_existing).await?, None));
                    }
                    // A fresh signing key explicitly starts a replacement attempt.
                    tx.execute_raw(statement(
                        "UPDATE iam_browser_states SET kind='consumed',terminated=TRUE,
                         password_hash=NULL,provider_subject=NULL WHERE reference_hash=$1 AND issuer=$2
                         AND kind IN ('pending','factor','provider_pending','provider_ready',
                                       'provider_failed','provider_factor','signup_working','signup_pending',
                                       'github_signup_pending','github_signup_ready','github_signup_failed',
                                       'enterprise_signup_pending','enterprise_signup_ready',
                                       'enterprise_signup_preview','enterprise_signup_failed')",
                        vec![old.reference_hash.into(), self.issuer.clone().into()],
                    ))
                    .await
                    .map_err(unavailable)?;
                }
                Err(BrowserSessionError::SessionUnavailable) => {}
                Err(error) => return Err(error),
            }
        }
        let (row, reference) = self.create_flow(tx, public_jwk).await?;
        Ok((
            self.restrict_flow(tx, row, guided_existing).await?,
            Some(reference),
        ))
    }
}

#[cfg(test)]
#[path = "browser_session_tests.rs"]
mod tests;

mod authenticator;
mod enterprise_signup;
mod established;
mod evidence;
#[path = "browser_session_factor.rs"]
mod factor;
mod github_signup;
mod link;
mod login_generation;
pub(crate) mod preparation;
mod provider;
mod signup;
mod work_admission;

#[async_trait]
impl BrowserSessionStore for PostgresBrowserSessionStore {
    async fn require_inactive_signup_session(
        &self,
        reference: &str,
    ) -> Result<(), BrowserSessionError> {
        self.verify_retained_signup_session(reference).await
    }

    async fn start_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        selection: EnterpriseSelection,
        return_to: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        self.begin_enterprise_signup(grant, selection, return_to)
            .await
    }

    async fn check_enterprise_signup(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        provider: &Provider,
    ) -> Result<(), BrowserSessionError> {
        self.pending_enterprise_signup(reference, flow_hash, provider)
            .await?
            .commit()
            .await
            .map_err(unavailable)
    }

    async fn record_enterprise_signup(
        &self,
        reference: &str,
        consumed: &iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        result: iam_domain::port::browser_session::EnterpriseSignupResult,
    ) -> Result<(), BrowserSessionError> {
        self.stage_enterprise_signup(reference, consumed, browser_hash, result)
            .await
    }

    async fn enterprise_signup_metadata(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<iam_domain::port::browser_session::BrowserSignupMetadata, BrowserSessionError> {
        self.preview_enterprise_signup(grant, reference, browser_hash)
            .await
    }

    async fn confirm_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        self.finalize_enterprise_signup(grant, reference, browser_hash, username, email)
            .await
    }

    async fn cancel_enterprise_signup(
        &self,
        grant: &BrowserGrant,
    ) -> Result<(), BrowserSessionError> {
        self.discard_enterprise_signup(grant).await
    }

    async fn start_github_signup(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError> {
        self.begin_github_signup(grant, return_to).await
    }

    async fn check_github_signup_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
    ) -> Result<(), BrowserSessionError> {
        self.check_github_signup(reference, flow_hash).await
    }

    async fn record_github_signup(
        &self,
        reference: &str,
        consumed: &iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        result: iam_domain::port::browser_session::BrowserSignupProviderResult,
    ) -> Result<(), BrowserSessionError> {
        self.record_github_signup_result(reference, consumed, browser_hash, result)
            .await
    }

    async fn github_signup_metadata(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<iam_domain::port::browser_session::BrowserSignupMetadata, BrowserSessionError> {
        self.read_github_signup(grant, reference, browser_hash)
            .await
    }

    async fn confirm_github_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        self.finalize_github_signup(grant, reference, browser_hash, username, email)
            .await
    }

    async fn begin_signup(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError> {
        self.reserve_registration(grant).await
    }

    async fn save_signup(
        &self,
        grant: &BrowserGrant,
        registration_token: &str,
    ) -> Result<(), BrowserSessionError> {
        self.record_registration(grant, registration_token).await
    }

    async fn claim_signup(
        &self,
        grant: &BrowserGrant,
    ) -> Result<iam_domain::port::browser_session::BrowserSignupClaim, BrowserSessionError> {
        self.claim_registration(grant).await
    }

    async fn release_signup_username(
        &self,
        grant: &BrowserGrant,
        claim: &iam_domain::port::browser_session::BrowserSignupClaim,
    ) -> Result<(), BrowserSessionError> {
        self.settle_registration(grant, claim, true).await
    }

    async fn finish_signup(
        &self,
        grant: &BrowserGrant,
        claim: &iam_domain::port::browser_session::BrowserSignupClaim,
    ) -> Result<(), BrowserSessionError> {
        self.settle_registration(grant, claim, false).await
    }

    async fn challenge(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        self.issue_challenge(operation, reference, public_jwk, false, None)
            .await
    }

    async fn challenge_for_auth(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
        guided_existing: bool,
        session_reference: Option<&str>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        if !matches!(
            operation,
            BrowserOperation::Password
                | BrowserOperation::GithubStart
                | BrowserOperation::EnterpriseStart
        ) {
            return Err(BrowserSessionError::InvalidRequest);
        }
        self.issue_challenge(
            operation,
            reference,
            public_jwk,
            guided_existing,
            session_reference,
        )
        .await
    }

    async fn challenge_login(
        &self,
        bootstrap: iam_domain::port::browser_session::BrowserLoginBootstrap<'_>,
    ) -> Result<BrowserChallenge, BrowserSessionError> {
        self.issue_login_challenge(bootstrap).await
    }

    async fn consume(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
    ) -> Result<BrowserGrant, BrowserSessionError> {
        if self.established.is_some() && !operation.uses_pending_reference() {
            return Err(BrowserSessionError::InvalidRequest);
        }
        if !valid_reference(reference) {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self.locked_state(&tx, &hash(reference), operation).await?;
        let key = BrowserPublicKey::parse(&row.public_jwk)
            .map_err(|_| BrowserSessionError::Unavailable)?;
        // At most eight candidates: no unverified JWT claim is trusted for row selection.
        let nonces = NonceRow::find_by_statement(statement(
            "SELECT nonce_hash,method,uri,issued_at,expires_at FROM iam_browser_challenges
             WHERE reference_hash=$1 AND operation=$2 AND NOT consumed AND expires_at>$3
             ORDER BY issued_at LIMIT 8 FOR UPDATE",
            vec![
                row.reference_hash.clone().into(),
                operation.name().into(),
                Utc::now().into(),
            ],
        ))
        .all(&tx)
        .await
        .map_err(unavailable)?;
        let uri = format!("{}/iam/api/browser/{}", self.origin, operation.route());
        let matched = nonces
            .into_iter()
            .find(|nonce| {
                if nonce.method != operation.method() || nonce.uri != uri {
                    return false;
                }
                let nonce_hash: [u8; 32] = match decode_hash(&nonce.nonce_hash) {
                    Some(hash) => hash,
                    None => return false,
                };
                verify_browser_proof(
                    proof,
                    &key,
                    &BrowserProofContext {
                        method: operation.method(),
                        uri: &uri,
                        nonce_hash: &nonce_hash,
                        issued_at: nonce.issued_at,
                        expires_at: nonce.expires_at,
                        now: Utc::now(),
                    },
                )
                .is_ok()
            })
            .ok_or(BrowserSessionError::SessionUnavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_challenges SET consumed=TRUE WHERE nonce_hash=$1",
            vec![matched.nonce_hash.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(BrowserGrant {
            reference_hash: row.reference_hash,
            operation,
            user_id: row.user_id,
        })
    }

    async fn finish_password(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        return_to: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        if grant.operation != BrowserOperation::Password {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let user = lock_user(&tx, snapshot.user_id)
            .await
            .map_err(unavailable)?;
        let row = self
            .locked_state(&tx, &grant.reference_hash, BrowserOperation::Password)
            .await?;
        let email = check_password_snapshot(&tx, &user, snapshot).await?;
        let factor = totp_credentials::Entity::find_by_id(user.id)
            .filter(totp_credentials::Column::LastUsedStep.is_not_null())
            .one(&tx)
            .await
            .map_err(unavailable)?
            .is_some();
        if factor {
            persist_pending_factor(&tx, &row, snapshot, return_to).await?;
            self.check_state(&row, BrowserOperation::Password)?;
            tx.commit().await.map_err(unavailable)?;
            return Ok(BrowserPasswordOutcome::PendingFactor);
        }
        let (reference, expires_at) = self
            .insert_session(&tx, &row, user.id, snapshot.auth_epoch, return_to)
            .await?;
        reset_password_failures(&tx, user.id).await?;
        self.check_state(&row, BrowserOperation::Password)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            reference,
            expires_at,
            snapshot.user_id,
            return_to,
            Some(email),
        ))
    }

    async fn admit_account(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError> {
        self.final_account_fence(grant, false).await.map(|_| ())
    }

    async fn finish_sign_in(&self, grant: &BrowserGrant) -> Result<bool, BrowserSessionError> {
        self.final_account_fence(grant, true).await
    }

    async fn change_authenticator(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
        action: iam_domain::port::browser_session::AuthenticatorAction,
    ) -> Result<iam_domain::port::browser_session::AuthenticatorResult, BrowserSessionError> {
        self.authenticator_action(operation, reference, proof, action)
            .await
    }

    async fn pending_factor(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserFactorAttempt, BrowserSessionError> {
        self.load_pending_factor(grant).await
    }

    async fn finish_mfa(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        proof: VerifiedTotpStep,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        self.commit_password_factor(grant, snapshot, proof).await
    }

    async fn renew(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError> {
        if grant.operation != BrowserOperation::Renew {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        self.touch_session(grant, None).await
    }

    async fn logout(&self, grant: &BrowserGrant) -> Result<(), BrowserSessionError> {
        if grant.operation != BrowserOperation::Logout {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != grant.user_id {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let changed = tx.execute_raw(statement(
            "UPDATE iam_browser_states SET terminated=TRUE WHERE reference_hash=$1 AND NOT terminated",
            vec![row.reference_hash.clone().into()],
        ))
        .await
        .map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        self.check_state(&row, BrowserOperation::Logout)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn established_lifecycle(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
    ) -> Result<(), BrowserSessionError> {
        self.established
            .as_ref()
            .ok_or(BrowserSessionError::Unavailable)?
            .apply(self, operation, reference, proof)
            .await
    }

    async fn complete_step_up_totp(
        &self,
        reference: &str,
        proof: &str,
        code: &str,
        replicated: bool,
    ) -> Result<DateTime<Utc>, BrowserSessionError> {
        let (grant, deadline) = self.authorize_step_up(reference, proof, replicated).await?;
        let user_id = grant
            .user_id
            .ok_or(BrowserSessionError::SessionUnavailable)?;
        let tx = self.transaction().await?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != Some(user_id) {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let totp_row = self
            .totp
            .charge_active_login_attempt(tx, user_id, true)
            .await
            .map_err(|err| iam_application::usecase::browser_session::map_factor_error(&err))?;
        let now = Utc::now();
        let verified = self
            .totp
            .verify_totp_step(user_id, &totp_row, code, now)
            .map_err(|err| iam_application::usecase::browser_session::map_factor_error(&err))?;
        let tx = self.transaction().await?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != Some(user_id) || deadline.is_some_and(|until| Utc::now() >= until) {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        crate::repository::totp::consume_totp_step(&tx, user_id, verified, now)
            .await
            .map_err(|err| iam_application::usecase::browser_session::map_factor_error(&err))?;
        update_step_up_timestamp(&tx, &row.reference_hash, now).await?;
        self.check_state(&row, BrowserOperation::StepUp)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(now)
    }

    async fn authorize_step_up(
        &self,
        reference: &str,
        proof: &str,
        replicated: bool,
    ) -> Result<(BrowserGrant, Option<DateTime<Utc>>), BrowserSessionError> {
        match (replicated, &self.established) {
            (true, Some(edge)) => {
                let (grant, until) = edge
                    .authorize(self, BrowserOperation::StepUp, reference, proof)
                    .await?;
                Ok((grant, Some(until)))
            }
            (true, None) => Err(BrowserSessionError::Unavailable),
            (false, _) => Ok((
                self.consume(BrowserOperation::StepUp, reference, proof)
                    .await?,
                None,
            )),
        }
    }

    async fn commit_step_up_password(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        deadline: Option<DateTime<Utc>>,
    ) -> Result<DateTime<Utc>, BrowserSessionError> {
        if grant.operation != BrowserOperation::StepUp || grant.user_id != Some(snapshot.user_id) {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let tx = self.transaction().await?;
        let user = lock_user(&tx, snapshot.user_id)
            .await
            .map_err(unavailable)?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != Some(snapshot.user_id)
            || deadline.is_some_and(|until| Utc::now() >= until)
        {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let has_totp = totp_credentials::Entity::find_by_id(user.id)
            .filter(totp_credentials::Column::LastUsedStep.is_not_null())
            .one(&tx)
            .await
            .map_err(unavailable)?
            .is_some();
        if has_totp {
            return Err(BrowserSessionError::InvalidCode);
        }
        check_password_snapshot(&tx, &user, snapshot).await?;
        let now = Utc::now();
        update_step_up_timestamp(&tx, &row.reference_hash, now).await?;
        self.check_state(&row, BrowserOperation::StepUp)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(now)
    }

    async fn start_github(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError> {
        self.begin_provider_flow(grant, return_to).await
    }

    async fn start_enterprise(
        &self,
        grant: &BrowserGrant,
        selection: EnterpriseSelection,
        return_to: &str,
    ) -> Result<EnterpriseStart, BrowserSessionError> {
        self.begin_work_provider_flow(grant, selection, return_to)
            .await
    }

    async fn check_enterprise_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        provider: &Provider,
    ) -> Result<(), BrowserSessionError> {
        self.check_provider_flow(reference, flow_hash, Some(provider))
            .await
    }

    async fn record_enterprise_callback(
        &self,
        flow_hash: [u8; 32],
        provider: &Provider,
        result: BrowserProviderResult,
    ) -> Result<(), BrowserSessionError> {
        self.record_provider_result(flow_hash, result, Some(provider))
            .await
    }

    async fn check_github_callback(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
    ) -> Result<(), BrowserSessionError> {
        self.check_provider_flow(reference, flow_hash, None).await
    }

    async fn record_github_callback(
        &self,
        flow_hash: [u8; 32],
        result: BrowserProviderResult,
    ) -> Result<(), BrowserSessionError> {
        self.record_provider_result(flow_hash, result, None).await
    }

    async fn finish_github(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        self.finalize_provider_flow(grant).await
    }

    async fn finish_github_factor(
        &self,
        grant: &BrowserGrant,
        code: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        self.finalize_provider_factor(grant, code).await
    }
}

fn decode_hash(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(value.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

async fn check_password_snapshot(
    tx: &DatabaseTransaction,
    user: &users::Model,
    snapshot: &PreparedPasswordAuthentication,
) -> Result<String, BrowserSessionError> {
    if user.id != snapshot.user_id
        || user.username.is_none()
        || user.lifecycle_status != "active"
        || user.password_sign_in_disabled
        || user.password_hash.as_deref() != Some(snapshot.password_hash.as_str())
        || read_epoch(&user.auth_epoch).map_err(unavailable)? != snapshot.auth_epoch
    {
        return Err(BrowserSessionError::InvalidCredentials);
    }
    let email = user_emails::Entity::find_by_id(snapshot.verified_email_id)
        .lock_exclusive()
        .one(tx)
        .await
        .map_err(unavailable)?
        .ok_or(BrowserSessionError::InvalidCredentials)?;
    if email.user_id != user.id || !email.is_verified {
        return Err(BrowserSessionError::InvalidCredentials);
    }
    Ok(email.email)
}

async fn persist_pending_factor(
    tx: &DatabaseTransaction,
    row: &StateRow,
    snapshot: &PreparedPasswordAuthentication,
    return_to: &str,
) -> Result<(), BrowserSessionError> {
    tx.execute_raw(statement(
        "UPDATE iam_browser_states SET kind='factor', user_id=$2, auth_epoch=$3,
         password_hash=$4,verified_email_id=$5,return_to=$6 WHERE reference_hash=$1",
        vec![
            row.reference_hash.clone().into(),
            snapshot.user_id.into(),
            snapshot.auth_epoch.to_string().into(),
            snapshot.password_hash.clone().into(),
            snapshot.verified_email_id.into(),
            return_to.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

impl PostgresBrowserSessionStore {
    async fn final_account_fence(
        &self,
        grant: &BrowserGrant,
        sign_in: bool,
    ) -> Result<bool, BrowserSessionError> {
        if grant.operation != BrowserOperation::Account {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != grant.user_id {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        // The user lock serializes concurrent sign-ins with activation and
        // the failure threshold. A later alert belongs to a later sign-in.
        let recommend = sign_in
            && tx
                .execute_raw(statement(
                    "DELETE FROM iam_totp_notices n USING iam_browser_states s
             WHERE s.reference_hash=$1 AND s.user_id=n.user_id AND s.created_at >= n.raised_at
               AND NOT EXISTS (SELECT 1 FROM totp_credentials t
                               WHERE t.user_id=n.user_id AND t.last_used_step IS NOT NULL)",
                    vec![grant.reference_hash.clone().into()],
                ))
                .await
                .map_err(unavailable)?
                .rows_affected()
                == 1;
        self.check_state(&row, BrowserOperation::Account)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(recommend)
    }

    async fn touch_session(
        &self,
        grant: &BrowserGrant,
        proof_deadline: Option<DateTime<Utc>>,
    ) -> Result<(), BrowserSessionError> {
        let tx = self.transaction().await?;
        let row = self.lock_session(&tx, &grant.reference_hash).await?;
        if row.user_id != grant.user_id {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let now = Utc::now();
        let changed = tx
            .execute_raw(statement(
                "UPDATE iam_browser_states SET idle_expires_at=LEAST(expires_at,$2)
             WHERE reference_hash=$1 AND NOT terminated AND expires_at>$3 AND idle_expires_at>$3
               AND ($4::timestamptz IS NULL OR clock_timestamp() < $4)",
                vec![
                    row.reference_hash.clone().into(),
                    (now + Duration::minutes(30)).into(),
                    now.into(),
                    proof_deadline.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        self.check_state(&row, BrowserOperation::Account)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn insert_session(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        user_id: Uuid,
        auth_epoch: u64,
        return_to: &str,
    ) -> Result<(String, DateTime<Utc>), BrowserSessionError> {
        self.insert_session_with_factor(tx, row, user_id, auth_epoch, return_to, None)
            .await
    }

    async fn insert_session_with_factor(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        user_id: Uuid,
        auth_epoch: u64,
        return_to: &str,
        local_factor_enrollment_id: Option<Uuid>,
    ) -> Result<(String, DateTime<Utc>), BrowserSessionError> {
        if row.login_generation.is_some() {
            self.claim_login_generation(tx, row).await?;
        }
        let reference = random_reference()?;
        let now = Utc::now();
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_states
             (reference_hash,issuer,kind,public_jwk,user_id,auth_epoch,return_to,
               created_at,expires_at,idle_expires_at,step_up_verified_at,guided_existing,local_factor_enrollment_id)
              VALUES ($1,$2,'session',$3,$4,$5,$6,$7,$8,$9,$7,$10,$11)",
            vec![
                hash(&reference).into(),
                self.issuer.clone().into(),
                row.public_jwk.clone().into(),
                user_id.into(),
                auth_epoch.to_string().into(),
                return_to.into(),
                now.into(),
                (now + Duration::hours(12)).into(),
                (now + Duration::minutes(30)).into(),
                row.guided_existing.into(),
                local_factor_enrollment_id.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='consumed',password_hash=NULL,provider_subject=NULL
             WHERE reference_hash=$1",
            vec![row.reference_hash.clone().into()],
        ))
        .await
        .map_err(unavailable)?;
        Ok((reference, now + Duration::hours(12)))
    }
}

async fn update_step_up_timestamp(
    tx: &DatabaseTransaction,
    reference_hash: &str,
    now: DateTime<Utc>,
) -> Result<(), BrowserSessionError> {
    let changed = tx
        .execute_raw(statement(
            "UPDATE iam_browser_states SET step_up_verified_at=$2
             WHERE reference_hash=$1 AND kind='session' AND NOT terminated
               AND expires_at>$2 AND idle_expires_at>$2",
            vec![reference_hash.into(), now.into()],
        ))
        .await
        .map_err(unavailable)?;
    if changed.rows_affected() != 1 {
        return Err(BrowserSessionError::SessionUnavailable);
    }
    Ok(())
}

async fn reset_password_failures(
    tx: &DatabaseTransaction,
    id: Uuid,
) -> Result<(), BrowserSessionError> {
    tx.execute_raw(statement(
        "UPDATE users SET password_failure_count=0 WHERE id=$1",
        vec![id.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

fn authenticated_outcome(
    reference: String,
    expires_at: DateTime<Utc>,
    user_id: Uuid,
    return_to: &str,
    password_login_email: Option<String>,
) -> BrowserPasswordOutcome {
    BrowserPasswordOutcome::Authenticated {
        admission: BrowserGrant {
            reference_hash: hash(&reference),
            operation: BrowserOperation::Account,
            user_id: Some(user_id),
        },
        reference,
        user_id,
        return_to: return_to.into(),
        expires_at,
        password_login_email,
    }
}
