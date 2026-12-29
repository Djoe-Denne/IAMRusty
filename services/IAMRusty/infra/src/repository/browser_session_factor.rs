//! Password-specific pending authority. Provider flows must supply their own
//! typed account authority, not manufacture one of these password snapshots.

use super::{
    authenticated_outcome, check_password_snapshot, lock_user, read_epoch, reset_password_failures,
    statement, unavailable, users, PostgresBrowserSessionStore, StateRow,
};
use crate::repository::totp::consume_totp_step;
use chrono::Utc;
use iam_application::usecase::browser_session::map_factor_error;
use iam_domain::{
    port::{
        browser_session::{
            BrowserFactorAttempt, BrowserGrant, BrowserOperation, BrowserPasswordOutcome,
            BrowserSessionError,
        },
        totp::VerifiedTotpStep,
    },
    service::password_authentication::PreparedPasswordAuthentication,
};
use sea_orm::{DatabaseTransaction, DbErr, FromQueryResult};
use uuid::Uuid;

#[derive(FromQueryResult)]
struct PendingRow {
    user_id: Uuid,
    auth_epoch: String,
    password_hash: String,
    verified_email_id: Uuid,
    return_to: String,
}

impl PendingRow {
    fn snapshot(&self) -> Result<PreparedPasswordAuthentication, BrowserSessionError> {
        Ok(PreparedPasswordAuthentication {
            user_id: self.user_id,
            auth_epoch: read_epoch(&self.auth_epoch).map_err(unavailable)?,
            verified_email_id: self.verified_email_id,
            password_hash: self.password_hash.clone(),
        })
    }
}

const fn flow_error(error: BrowserSessionError) -> BrowserSessionError {
    match error {
        BrowserSessionError::SessionUnavailable | BrowserSessionError::InvalidCredentials => {
            BrowserSessionError::FlowUnavailable
        }
        error => error,
    }
}

impl PostgresBrowserSessionStore {
    pub(super) async fn lock_factor(
        &self,
        tx: &DatabaseTransaction,
        reference_hash: &str,
    ) -> Result<(StateRow, users::Model), BrowserSessionError> {
        let first = self
            .state(tx, reference_hash, false)
            .await
            .map_err(flow_error)?;
        let id = first.user_id.ok_or(BrowserSessionError::FlowUnavailable)?;
        let user = lock_user(tx, id).await.map_err(|error| match error {
            DbErr::RecordNotFound(_) => BrowserSessionError::FlowUnavailable,
            _ => BrowserSessionError::Unavailable,
        })?;
        let row = self
            .state(tx, reference_hash, true)
            .await
            .map_err(flow_error)?;
        self.check_state(&row, BrowserOperation::Mfa)?;
        if row.login_generation.is_some() && !row.work_bound {
            self.lock_login_generation(tx, &row).await?;
        }
        if row.user_id != Some(id)
            || row.auth_epoch.as_deref() != Some(user.auth_epoch.as_str())
            || user.username.is_none()
            || user.lifecycle_status != "active"
        {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        read_epoch(&user.auth_epoch).map_err(unavailable)?;
        Ok((row, user))
    }

    async fn pending_row(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
    ) -> Result<PendingRow, BrowserSessionError> {
        PendingRow::find_by_statement(statement(
            "SELECT user_id,auth_epoch,password_hash,verified_email_id,return_to
             FROM iam_browser_states WHERE reference_hash=$1 AND issuer=$2 AND kind='factor'",
            vec![
                row.reference_hash.clone().into(),
                self.issuer.clone().into(),
            ],
        ))
        .one(tx)
        .await
        .map_err(unavailable)?
        .ok_or(BrowserSessionError::FlowUnavailable)
    }

    pub(super) async fn validate_recovery_source(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
        user: &users::Model,
    ) -> Result<(), BrowserSessionError> {
        if row.kind == "provider_factor" {
            return self.validate_recovery_provider(tx, row, user).await;
        }
        let snapshot = self.pending_row(tx, row).await?.snapshot()?;
        check_password_snapshot(tx, user, &snapshot)
            .await
            .map_err(flow_error)?;
        Ok(())
    }

    pub(super) async fn load_pending_factor(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserFactorAttempt, BrowserSessionError> {
        if grant.operation != BrowserOperation::Mfa {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let (row, user) = self.lock_factor(&tx, &grant.reference_hash).await?;
        if row.user_id != grant.user_id {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        if row.kind == "provider_factor" {
            tx.commit().await.map_err(unavailable)?;
            return Ok(BrowserFactorAttempt::Github);
        }
        let pending = self.pending_row(&tx, &row).await?;
        let snapshot = pending.snapshot()?;
        check_password_snapshot(&tx, &user, &snapshot)
            .await
            .map_err(flow_error)?;
        self.check_state(&row, BrowserOperation::Mfa)?;
        // No lifetime, attempt or session mutation is attached to reading this snapshot.
        tx.commit().await.map_err(unavailable)?;
        Ok(BrowserFactorAttempt::Password(snapshot))
    }

    pub(super) async fn commit_password_factor(
        &self,
        grant: &BrowserGrant,
        snapshot: &PreparedPasswordAuthentication,
        proof: VerifiedTotpStep,
    ) -> Result<BrowserPasswordOutcome, BrowserSessionError> {
        if grant.operation != BrowserOperation::Mfa {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let (row, user) = self.lock_factor(&tx, &grant.reference_hash).await?;
        let pending = self.pending_row(&tx, &row).await?;
        if row.user_id != grant.user_id
            || pending.user_id != snapshot.user_id
            || read_epoch(&pending.auth_epoch).map_err(unavailable)? != snapshot.auth_epoch
            || pending.password_hash != snapshot.password_hash
            || pending.verified_email_id != snapshot.verified_email_id
        {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        let email = check_password_snapshot(&tx, &user, snapshot)
            .await
            .map_err(flow_error)?;
        let verified_enrollment = proof.enrollment_id;
        consume_totp_step(&tx, user.id, proof, Utc::now())
            .await
            .map_err(|error| map_factor_error(&error))?;
        let (reference, expires_at) = self
            .insert_session_with_factor(
                &tx,
                &row,
                user.id,
                snapshot.auth_epoch,
                &pending.return_to,
                Some(verified_enrollment),
            )
            .await?;
        reset_password_failures(&tx, user.id).await?;
        self.check_state(&row, BrowserOperation::Mfa)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            reference,
            expires_at,
            user.id,
            &pending.return_to,
            Some(email),
        ))
    }
}
