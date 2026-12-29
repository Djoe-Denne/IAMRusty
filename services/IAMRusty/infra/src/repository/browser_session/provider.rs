//! GitHub browser continuation on the same writer as password browser sessions.

use super::{
    authenticated_outcome, decode_hash, hash, lock_user, read_epoch, statement, unavailable, users,
    valid_reference, PostgresBrowserSessionStore, StateRow,
};
use crate::repository::totp::{active, consume_totp_step};
use chrono::Utc;
use iam_application::usecase::browser_session::map_factor_error;
use iam_domain::entity::provider::Provider;
use iam_domain::port::browser_session::{
    BrowserGrant, BrowserOperation, BrowserPasswordOutcome, BrowserProviderResult,
    BrowserSessionError,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, FromQueryResult};

#[derive(FromQueryResult)]
struct ProviderResult {
    return_to: String,
    provider_subject: Option<String>,
    provider_error: Option<String>,
}

impl PostgresBrowserSessionStore {
    pub(super) async fn begin_provider_flow(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], BrowserSessionError> {
        if grant.operation != BrowserOperation::GithubStart {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self
            .locked_state(&tx, &grant.reference_hash, BrowserOperation::GithubStart)
            .await?;
        let flow_hash = decode_hash(&row.reference_hash).ok_or(BrowserSessionError::Unavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='provider_pending',return_to=$2
             WHERE reference_hash=$1",
            vec![row.reference_hash.into(), return_to.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(flow_hash)
    }

    pub(super) async fn check_provider_flow(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        provider: Option<&Provider>,
    ) -> Result<(), BrowserSessionError> {
        if !valid_reference(reference) || decode_hash(&hash(reference)) != Some(flow_hash) {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let pending = self
            .state(&tx, &encode_hash(flow_hash), provider.is_some())
            .await?;
        check_provider_pending(&pending)?;
        self.check_callback_provider(&tx, &pending, provider)
            .await?;
        tx.commit().await.map_err(unavailable)
    }

    pub(super) async fn record_provider_result(
        &self,
        flow_hash: [u8; 32],
        result: BrowserProviderResult,
        provider: Option<&Provider>,
    ) -> Result<(), BrowserSessionError> {
        let tx = self.transaction().await?;
        let row = self.state(&tx, &encode_hash(flow_hash), true).await?;
        check_provider_pending(&row)?;
        self.check_callback_provider(&tx, &row, provider).await?;
        let (kind, user_id, epoch, subject, error) = match result {
            BrowserProviderResult::Linked {
                user_id,
                auth_epoch,
                subject,
            } => (
                "provider_ready",
                Some(user_id),
                Some(auth_epoch.to_string()),
                Some(subject),
                None,
            ),
            BrowserProviderResult::Cancelled => {
                ("provider_failed", None, None, None, Some("cancelled"))
            }
            BrowserProviderResult::Rejected => {
                ("provider_failed", None, None, None, Some("rejected"))
            }
            BrowserProviderResult::Unavailable => {
                ("provider_failed", None, None, None, Some("unavailable"))
            }
        };
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind=$2,user_id=$3,auth_epoch=$4,
             provider_subject=$5,provider_error=$6 WHERE reference_hash=$1",
            vec![
                row.reference_hash.into(),
                kind.into(),
                user_id.into(),
                epoch.into(),
                subject.into(),
                error.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn verified_login_provider(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
    ) -> Result<Option<Provider>, BrowserSessionError> {
        let provider = self.verified_work_provider(tx, row).await?;
        if row.work_bound || row.login_generation.is_some() {
            self.lock_login_generation(tx, row).await?;
        }
        Ok(provider)
    }

    async fn check_callback_provider(
        &self,
        tx: &DatabaseTransaction,
        state: &StateRow,
        provider: Option<&Provider>,
    ) -> Result<(), BrowserSessionError> {
        if state.work_bound != provider.is_some()
            || self.verified_login_provider(tx, state).await?.as_ref() != provider
        {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        Ok(())
    }

    pub(super) async fn finalize_provider_flow(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        if grant.operation != BrowserOperation::Complete {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let Some(user_id) = grant.user_id else {
            return reject_completed_provider(tx, self, grant).await;
        };
        let user = lock_user(&tx, user_id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => BrowserSessionError::FlowUnavailable,
            _ => BrowserSessionError::Unavailable,
        })?;
        let row = self
            .locked_state(&tx, &grant.reference_hash, BrowserOperation::Complete)
            .await?;
        let details = provider_result(&tx, &row.reference_hash).await?;
        self.validate_provider_account(&tx, &row, &user, &details)
            .await?;

        if active(user_id)
            .one(&tx)
            .await
            .map_err(unavailable)?
            .is_some()
        {
            set_provider_kind(&tx, &row.reference_hash, "provider_factor").await?;
            self.check_state(&row, BrowserOperation::Complete)?;
            tx.commit().await.map_err(unavailable)?;
            return Ok(BrowserPasswordOutcome::PendingFactor);
        }
        let auth_epoch = read_epoch(&user.auth_epoch).map_err(unavailable)?;
        let (reference, expires_at) = self
            .insert_session(&tx, &row, user_id, auth_epoch, &details.return_to)
            .await?;
        self.check_state(&row, BrowserOperation::Complete)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            reference,
            expires_at,
            user_id,
            &details.return_to,
            None,
        ))
    }

    pub(super) async fn finalize_provider_factor(
        &self,
        grant: &BrowserGrant,
        code: &str,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        let tx = self.transaction().await?;
        let (_, user, _) = self.lock_provider_factor(&tx, grant).await?;
        let attempt = self
            .totp
            .charge_active_login_attempt(tx, user.id, !code.is_empty())
            .await
            .map_err(|error| map_factor_error(&error))?;
        let proof = self
            .totp
            .verify_totp_step(user.id, &attempt, code, Utc::now())
            .map_err(|error| map_factor_error(&error))?;

        let tx = self.transaction().await?;
        let (row, user, details) = self.lock_provider_factor(&tx, grant).await?;
        let auth_epoch = read_epoch(&user.auth_epoch).map_err(unavailable)?;
        let verified_enrollment = proof.enrollment_id;
        consume_totp_step(&tx, user.id, proof, Utc::now())
            .await
            .map_err(|error| map_factor_error(&error))?;
        let (reference, expires_at) = self
            .insert_session_with_factor(
                &tx,
                &row,
                user.id,
                auth_epoch,
                &details.return_to,
                Some(verified_enrollment),
            )
            .await?;
        self.check_state(&row, BrowserOperation::Mfa)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            reference,
            expires_at,
            user.id,
            &details.return_to,
            None,
        ))
    }

    pub(super) async fn validate_recovery_provider(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        user: &users::Model,
    ) -> Result<(), BrowserSessionError> {
        let details = provider_result(tx, &row.reference_hash).await?;
        self.validate_provider_account(tx, row, user, &details)
            .await
    }

    async fn lock_provider_factor(
        &self,
        tx: &DatabaseTransaction,
        grant: &BrowserGrant,
    ) -> Result<(StateRow, users::Model, ProviderResult), BrowserSessionError> {
        if grant.operation != BrowserOperation::Mfa {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let (row, user) = self.lock_factor(tx, &grant.reference_hash).await?;
        if row.kind != "provider_factor" || row.user_id != grant.user_id {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let details = provider_result(tx, &row.reference_hash).await?;
        self.validate_provider_account(tx, &row, &user, &details)
            .await?;
        Ok((row, user, details))
    }

    async fn validate_provider_account(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        user: &users::Model,
        details: &ProviderResult,
    ) -> Result<(), BrowserSessionError> {
        let provider = self.verified_login_provider(tx, row).await?;
        validate_linked_provider_account(
            tx,
            row,
            user,
            details,
            &self.issuer,
            provider.as_ref().map_or("github", Provider::as_str),
        )
        .await
    }
}

fn encode_hash(hash: [u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in hash {
        encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
        encoded.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    encoded
}

fn check_provider_pending(row: &StateRow) -> Result<(), BrowserSessionError> {
    if row.kind != "provider_pending" || row.terminated || Utc::now() >= row.expires_at {
        return Err(BrowserSessionError::FlowUnavailable);
    }
    Ok(())
}

async fn provider_result(
    tx: &DatabaseTransaction,
    reference_hash: &str,
) -> Result<ProviderResult, BrowserSessionError> {
    ProviderResult::find_by_statement(statement(
        "SELECT return_to,provider_subject,provider_error
         FROM iam_browser_states WHERE reference_hash=$1",
        vec![reference_hash.into()],
    ))
    .one(tx)
    .await
    .map_err(unavailable)?
    .ok_or(BrowserSessionError::FlowUnavailable)
}

async fn set_provider_kind(
    tx: &DatabaseTransaction,
    reference_hash: &str,
    kind: &str,
) -> Result<(), BrowserSessionError> {
    tx.execute_raw(statement(
        "UPDATE iam_browser_states SET kind=$2 WHERE reference_hash=$1",
        vec![reference_hash.into(), kind.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

async fn reject_completed_provider(
    tx: DatabaseTransaction,
    store: &PostgresBrowserSessionStore,
    grant: &BrowserGrant,
) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
    let row = store
        .locked_state(&tx, &grant.reference_hash, BrowserOperation::Complete)
        .await?;
    store.verified_login_provider(&tx, &row).await?;
    let details = provider_result(&tx, &row.reference_hash).await?;
    let error = match details.provider_error.as_deref() {
        Some("cancelled") => BrowserSessionError::ProviderCancelled,
        Some("rejected") => BrowserSessionError::ProviderAuthenticationFailed,
        Some("unavailable") => BrowserSessionError::Unavailable,
        _ => BrowserSessionError::FlowUnavailable,
    };
    set_provider_kind(&tx, &row.reference_hash, "consumed").await?;
    tx.commit().await.map_err(unavailable)?;
    Err(error)
}

async fn validate_linked_provider_account(
    tx: &DatabaseTransaction,
    row: &StateRow,
    user: &users::Model,
    details: &ProviderResult,
    issuer: &str,
    provider: &str,
) -> Result<(), BrowserSessionError> {
    if row.user_id != Some(user.id)
        || row.auth_epoch.as_deref() != Some(user.auth_epoch.as_str())
        || user.username.is_none()
        || user.lifecycle_status != "active"
    {
        return Err(BrowserSessionError::FlowUnavailable);
    }
    let subject = details
        .provider_subject
        .as_deref()
        .ok_or(BrowserSessionError::FlowUnavailable)?;
    let linked = tx
        .query_one_raw(statement(
            "SELECT p.id FROM provider_tokens p JOIN identities i ON i.user_id=p.user_id
             WHERE p.user_id=$1 AND p.provider=$5 AND p.provider_user_id=$2
               AND i.issuer=$3 AND i.subject=$4 AND i.kind='platform'
               AND ((NOT $6 AND p.work_connection_id IS NULL) OR
                    ($6 AND p.work_connection_id = (
                        SELECT connection_id FROM iam_browser_work_attempts WHERE reference_hash=$7
                    )))
             FOR UPDATE OF p, i",
            vec![
                user.id.into(),
                subject.into(),
                issuer.into(),
                user.id.to_string().into(),
                provider.into(),
                row.work_bound.into(),
                row.reference_hash.clone().into(),
            ],
        ))
        .await
        .map_err(unavailable)?
        .is_some();
    if !linked {
        return Err(BrowserSessionError::ProviderAuthenticationFailed);
    }
    Ok(())
}
