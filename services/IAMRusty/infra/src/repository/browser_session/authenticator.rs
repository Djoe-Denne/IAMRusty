//! Authenticator replacement and lost-app recovery share only the pending
//! setup and atomic rotation. Their sign-in authorities are not interchangeable.
use super::{read_epoch, statement, unavailable, PostgresBrowserSessionStore, StateRow};
use crate::repository::totp::{active, rotate_recovery, step};
use chrono::{DateTime, Utc};
use iam_application::usecase::browser_session::map_factor_error;
use iam_domain::{
    entity::events::AuthenticatorChanged,
    port::{
        browser_session::{
            AuthenticatorAction as Action, AuthenticatorResult as Outcome, BrowserGrant,
            BrowserOperation as Operation, BrowserSessionError as Error, BrowserSessionStore,
        },
        totp::TotpEnrollment,
    },
};
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use sha2::{Digest, Sha256};
use uuid::Uuid;

struct Authority {
    row: StateRow,
    owner: Uuid,
    epoch: String,
    previous: Uuid,
    recovery: bool,
}

impl PostgresBrowserSessionStore {
    async fn change_authority(
        &self,
        tx: &DatabaseTransaction,
        grant: &BrowserGrant,
    ) -> Result<Authority, Error> {
        let recovery = grant.operation == Operation::Mfa;
        let row = if recovery {
            let (row, user) = self.lock_factor(tx, &grant.reference_hash).await?;
            self.validate_recovery_source(tx, &row, &user).await?;
            row
        } else {
            self.lock_session(tx, &grant.reference_hash).await?
        };
        let owner = row
            .user_id
            .filter(|id| Some(*id) == grant.user_id)
            .ok_or(Error::FlowUnavailable)?;
        let epoch = row.auth_epoch.clone().ok_or(Error::FlowUnavailable)?;
        let factor = active(owner)
            .one(tx)
            .await
            .map_err(unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        Ok(Authority {
            row,
            owner,
            epoch,
            previous: factor.enrollment_id,
            recovery,
        })
    }

    pub(super) async fn authenticator_action(
        &self,
        operation: Operation,
        reference: &str,
        proof: &str,
        action: Action,
    ) -> Result<Outcome, Error> {
        let (grant, deadline) = match (operation, &self.established) {
            (Operation::Authenticator, Some(edge)) => {
                let (grant, until) = edge.authorize(self, operation, reference, proof).await?;
                (grant, Some(until))
            }
            (Operation::Authenticator | Operation::Mfa, _) => {
                (self.consume(operation, reference, proof).await?, None)
            }
            _ => return Err(Error::InvalidRequest),
        };
        if matches!(action, Action::Recover { .. } | Action::Confirm { .. }) {
            // Debit prior to verifying a code, including on invalid input.
            let tx = self.transaction().await?;
            let authority = self.change_authority(&tx, &grant).await?;
            self.totp
                .charge_active_login_attempt(tx, authority.owner, true)
                .await
                .map_err(|error| map_factor_error(&error))?;
        }
        let tx = self.transaction().await?;
        let authority = self.change_authority(&tx, &grant).await?;
        if !authority.recovery
            && browser_session_proof::step_up::require_fresh_step_up(
                browser_session_proof::step_up::HighBlastRadiusAction::ChangeMfaOrRecoveryFactors,
                authority.row.step_up_verified_at,
                Utc::now(),
            )
            .is_err()
        {
            return Err(Error::StepUpRequired(
                browser_session_proof::step_up::HighBlastRadiusAction::ChangeMfaOrRecoveryFactors
                    .as_str(),
            ));
        }
        let outcome = match action {
            Action::Request if !authority.recovery => request_change(&tx, &authority).await?,
            Action::Begin { request_id } if !authority.recovery => {
                self.stage_app(&tx, &authority, Some(request_id)).await?
            }
            Action::Recover { recovery_code } if authority.recovery => {
                check_backup(&tx, &authority, &recovery_code).await?;
                self.stage_app(&tx, &authority, None).await?
            }
            Action::Cancel { enrollment_id } => {
                take_setup(&tx, &authority, enrollment_id).await?;
                Outcome::Cancelled
            }
            Action::Confirm {
                enrollment_id,
                code,
            } => {
                self.commit_app(&tx, &authority, enrollment_id, &code)
                    .await?
            }
            _ => return Err(Error::InvalidRequest),
        };
        self.check_state(&authority.row, operation)?;
        if deadline.is_some_and(|until| Utc::now() >= until) {
            return Err(Error::SessionUnavailable);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(outcome)
    }

    async fn stage_app(
        &self,
        tx: &DatabaseTransaction,
        auth: &Authority,
        request: Option<Uuid>,
    ) -> Result<Outcome, Error> {
        let id = Uuid::new_v4();
        let cipher = self.totp.cipher().map_err(|_| Error::Unavailable)?;
        let (otpauth_uri, sealed) = cipher
            .provision(auth.owner, id)
            .map_err(|_| Error::Unavailable)?;
        let params = vec![
            auth.owner.into(),
            auth.previous.into(),
            auth.epoch.clone().into(),
            auth.row.reference_hash.clone().into(),
            id.into(),
            sealed.into(),
            request.unwrap_or_else(Uuid::new_v4).into(),
        ];
        let sql = if request.is_some() {
            // The new session must postdate the request, use the same owner,
            // and prove the active old app. Renewing the original is insufficient.
            "UPDATE iam_authenticator_changes c SET reference_hash=$4, enrollment_id=$5, sealed_seed=$6
             FROM iam_browser_states s WHERE c.user_id=$1 AND c.previous_id=$2 AND c.auth_epoch=$3
             AND c.request_id=$7 AND NOT c.recovery AND c.enrollment_id IS NULL
             AND c.expires_at>clock_timestamp() AND c.reference_hash<>$4
             AND s.reference_hash=$4 AND s.user_id=c.user_id AND s.created_at>c.requested_at
             AND s.local_factor_enrollment_id=c.previous_id"
        } else {
            "INSERT INTO iam_authenticator_changes
                (user_id,previous_id,auth_epoch,reference_hash,enrollment_id,sealed_seed,request_id,recovery,expires_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,TRUE,clock_timestamp()+interval '10 minutes')
             ON CONFLICT(user_id) DO UPDATE SET previous_id=$2,auth_epoch=$3,reference_hash=$4,
                enrollment_id=$5,sealed_seed=$6,request_id=$7,recovery=TRUE,
                requested_at=clock_timestamp(),expires_at=EXCLUDED.expires_at"
        };
        if tx
            .execute_raw(statement(sql, params))
            .await
            .map_err(unavailable)?
            .rows_affected()
            != 1
        {
            return Err(Error::FlowUnavailable);
        }
        Ok(Outcome::Prepared(TotpEnrollment { id, otpauth_uri }))
    }

    async fn commit_app(
        &self,
        tx: &DatabaseTransaction,
        auth: &Authority,
        id: Uuid,
        code: &str,
    ) -> Result<Outcome, Error> {
        // The delete rolls back together with the factor on every error.
        let (sealed, expires_at) = take_setup(tx, auth, id).await?;
        let cipher = self.totp.cipher().map_err(|_| Error::Unavailable)?;
        let matched = cipher
            .verify(auth.owner, id, &sealed, code, step(Utc::now()), None)
            .map_err(|error| map_factor_error(&error))?;
        let next = read_epoch(&auth.epoch)
            .map_err(unavailable)?
            .checked_add(1)
            .ok_or(Error::Unavailable)?
            .to_string();
        let changed = tx
            .execute_raw(statement(
                "UPDATE totp_credentials SET enrollment_id=$2, sealed_seed=$3, last_used_step=$4,
                login_window_started_at=NULL,login_attempts=0
             WHERE user_id=$1 AND enrollment_id=$5 AND last_used_step IS NOT NULL",
                vec![
                    auth.owner.into(),
                    id.into(),
                    sealed.into(),
                    matched.into(),
                    auth.previous.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(Error::FlowUnavailable);
        }
        let backup = rotate_recovery(tx, auth.owner, id)
            .await
            .map_err(|_| Error::Unavailable)?;
        advance_account(tx, auth, id, &next).await?;
        notify_owner(tx, auth.owner).await?;
        if Utc::now() >= expires_at {
            return Err(Error::FlowUnavailable);
        }
        Ok(Outcome::Confirmed(backup))
    }
}

async fn request_change(tx: &DatabaseTransaction, auth: &Authority) -> Result<Outcome, Error> {
    let id = Uuid::new_v4();
    tx.execute_raw(statement(
        "INSERT INTO iam_authenticator_changes
             (user_id,previous_id,auth_epoch,reference_hash,request_id,recovery,expires_at)
         VALUES ($1,$2,$3,$4,$5,FALSE,clock_timestamp()+interval '10 minutes')
         ON CONFLICT(user_id) DO UPDATE SET previous_id=$2,auth_epoch=$3,reference_hash=$4,
             request_id=$5,recovery=FALSE,enrollment_id=NULL,sealed_seed=NULL,
             requested_at=clock_timestamp(),expires_at=EXCLUDED.expires_at",
        vec![
            auth.owner.into(),
            auth.previous.into(),
            auth.epoch.clone().into(),
            auth.row.reference_hash.clone().into(),
            id.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    Ok(Outcome::Requested(id))
}

async fn check_backup(tx: &DatabaseTransaction, auth: &Authority, code: &str) -> Result<(), Error> {
    if !super::valid_reference(code) {
        return Err(Error::InvalidCode);
    }
    let digest = Sha256::digest(code.as_bytes()).to_vec();
    tx.query_one_raw(statement(
        "SELECT 1 FROM iam_totp_recovery WHERE user_id=$1 AND enrollment_id=$2 AND digest=$3",
        vec![auth.owner.into(), auth.previous.into(), digest.into()],
    ))
    .await
    .map_err(unavailable)?
    .ok_or(Error::InvalidCode)?;
    Ok(())
}

async fn take_setup(
    tx: &DatabaseTransaction,
    auth: &Authority,
    id: Uuid,
) -> Result<(Vec<u8>, DateTime<Utc>), Error> {
    let row = tx
        .query_one_raw(statement(
            "DELETE FROM iam_authenticator_changes
         WHERE user_id=$1 AND previous_id=$2 AND auth_epoch=$3 AND reference_hash=$4
           AND enrollment_id=$5 AND recovery=$6 AND expires_at>clock_timestamp()
         RETURNING sealed_seed,expires_at",
            vec![
                auth.owner.into(),
                auth.previous.into(),
                auth.epoch.clone().into(),
                auth.row.reference_hash.clone().into(),
                id.into(),
                auth.recovery.into(),
            ],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::FlowUnavailable)?;
    Ok((
        row.try_get("", "sealed_seed").map_err(unavailable)?,
        row.try_get("", "expires_at").map_err(unavailable)?,
    ))
}

async fn advance_account(
    tx: &DatabaseTransaction,
    auth: &Authority,
    id: Uuid,
    epoch: &str,
) -> Result<(), Error> {
    let updated = tx
        .execute_raw(statement(
            "UPDATE users SET auth_epoch=$2 WHERE id=$1 AND auth_epoch=$3",
            vec![auth.owner.into(), epoch.into(), auth.epoch.clone().into()],
        ))
        .await
        .map_err(unavailable)?;
    if updated.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    let survivor = if auth.recovery {
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='consumed',password_hash=NULL,provider_subject=NULL
             WHERE reference_hash=$1 AND user_id=$2 AND kind IN ('factor','provider_factor')",
            vec![auth.row.reference_hash.clone().into(), auth.owner.into()],
        ))
        .await
    } else {
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET auth_epoch=$3, local_factor_enrollment_id=$4
             WHERE reference_hash=$1 AND user_id=$2 AND kind='session' AND NOT terminated
               AND local_factor_enrollment_id=$5",
            vec![
                auth.row.reference_hash.clone().into(),
                auth.owner.into(),
                epoch.into(),
                id.into(),
                auth.previous.into(),
            ],
        ))
        .await
    }
    .map_err(unavailable)?;
    if survivor.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}

async fn notify_owner(tx: &DatabaseTransaction, owner: Uuid) -> Result<(), Error> {
    let recipient = tx
        .query_one_raw(statement(
            r#"SELECT e.email FROM user_emails e
           WHERE e.user_id=$1 AND (e.is_verified OR EXISTS (
               SELECT 1 FROM profile_email_verifications p
               WHERE p.address_id=e.id AND p.user_id=e.user_id AND p.email=e.email COLLATE "C"
                 AND p.confirmed_at IS NOT NULL))
           ORDER BY e.is_primary DESC,e.id LIMIT 1 FOR UPDATE OF e"#,
            vec![owner.into()],
        ))
        .await
        .map_err(unavailable)?;
    if let Some(row) = recipient {
        let email = row.try_get("", "email").map_err(unavailable)?;
        let event = AuthenticatorChanged::new(owner, email);
        OutboxRecorder
            .record(tx, &event)
            .await
            .map_err(|_| Error::Unavailable)?;
    }
    Ok(())
}
