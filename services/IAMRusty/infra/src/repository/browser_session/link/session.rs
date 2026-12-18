use super::{session_error, storage, Context, Error, PostgresBrowserSessionStore};
use crate::repository::browser_session::statement;
use crate::repository::browser_session::StateRow;
use chrono::{DateTime, Utc};
use iam_domain::port::{browser_link::BrowserLinkRecency, browser_session::BrowserOperation};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

pub(super) async fn invalidate(context: &Context) -> Result<(), Error> {
    context
        .tx
        .execute_raw(statement(
            "UPDATE iam_browser_link_attempts SET status='invalidated',
         preparation_digest=NULL,preparation_payload=NULL,failure=NULL
         WHERE session_reference_hash=$1 AND status IN ('pending','ready','failed')",
            vec![context.session.reference_hash.clone().into()],
        ))
        .await
        .map_err(storage)?;
    Ok(())
}

impl PostgresBrowserSessionStore {
    pub(super) async fn authorized_link_context(
        &self,
        operation: BrowserOperation,
        reference: &str,
        proof: &str,
        policy: Option<BrowserLinkRecency>,
    ) -> Result<Context, Error> {
        // The shared replay write completes before link_context takes account/session locks.
        if !matches!(
            operation,
            BrowserOperation::GithubLinkStart
                | BrowserOperation::GithubLinkComplete
                | BrowserOperation::GithubLinkConfirm
                | BrowserOperation::EnterpriseLinkStart
                | BrowserOperation::EnterpriseLinkComplete
                | BrowserOperation::EnterpriseLinkConfirm
                | BrowserOperation::EnterpriseLinkCancel
                | BrowserOperation::EnterpriseTestStart
        ) {
            return Err(Error::InvalidRequest);
        }
        if policy.is_none() {
            return Err(Error::Unavailable);
        }
        let (grant, deadline) = self
            .established
            .as_ref()
            .ok_or(Error::Unavailable)?
            .authorize(self, operation, reference, proof)
            .await
            .map_err(|error| session_error(&error))?;
        let context = self.link_context(reference, policy, Some(deadline)).await?;
        if grant.user_id != Some(context.user_id)
            || grant.reference_hash != context.session.reference_hash
        {
            return Err(Error::SessionUnavailable);
        }
        Ok(context)
    }

    pub(super) async fn link_context(
        &self,
        reference: &str,
        policy: Option<BrowserLinkRecency>,
        deadline: Option<DateTime<Utc>>,
    ) -> Result<Context, Error> {
        let policy = policy.ok_or(Error::Unavailable)?;
        if !super::super::valid_reference(reference) {
            return Err(Error::SessionUnavailable);
        }
        let tx = self
            .transaction()
            .await
            .map_err(|error| session_error(&error))?;
        // lock_session reads the ID, then locks account -> session and fences the epoch.
        let session = self
            .lock_session(&tx, &super::super::hash(reference))
            .await
            .map_err(|error| session_error(&error))?;
        let user_id = session.user_id.ok_or(Error::SessionUnavailable)?;
        let (authenticated_at, factor_current) =
            authentication_evidence(&tx, &session, user_id).await?;
        let context = Context {
            tx,
            session,
            user_id,
            proof_deadline: deadline,
            authenticated_at,
            policy,
        };
        let failure = if !policy.allows(authenticated_at, Utc::now()) || !factor_current {
            Some(Error::ReauthenticationRequired)
        } else if context.session.guided_existing && !has_verified_address(&context).await? {
            Some(Error::VerifiedAddressRequired)
        } else {
            None
        };
        if let Some(error) = failure {
            invalidate(&context).await?;
            context.tx.commit().await.map_err(storage)?;
            return Err(error);
        }
        context
            .tx
            .execute_unprepared("SAVEPOINT browser_link_business")
            .await
            .map_err(storage)?;
        if let Err(error) = self.check_link_deadline(&context) {
            return discard(context, error).await;
        }
        Ok(context)
    }

    fn check_link_deadline(&self, context: &Context) -> Result<(), Error> {
        self.check_state(&context.session, BrowserOperation::Account)
            .map_err(|error| session_error(&error))?;
        if context
            .proof_deadline
            .is_some_and(|deadline| Utc::now() >= deadline)
        {
            return Err(Error::SessionUnavailable);
        }
        if !context.policy.allows(context.authenticated_at, Utc::now()) {
            return Err(Error::ReauthenticationRequired);
        }
        Ok(())
    }

    pub(super) async fn commit_link_context(&self, context: Context) -> Result<(), Error> {
        if let Err(error) = self.check_link_deadline(&context) {
            return discard(context, error).await;
        }
        context.tx.commit().await.map_err(storage)
    }
}

async fn authentication_evidence(
    tx: &DatabaseTransaction,
    session: &StateRow,
    user_id: Uuid,
) -> Result<(DateTime<Utc>, bool), Error> {
    let evidence = tx.query_one_raw(statement(
        "SELECT created_at,local_factor_enrollment_id FROM iam_browser_states WHERE reference_hash=$1",
        vec![session.reference_hash.clone().into()],
    )).await.map_err(storage)?.ok_or(Error::Unavailable)?;
    let authenticated_at = evidence.try_get("", "created_at").map_err(storage)?;
    let recorded: Option<Uuid> = evidence
        .try_get("", "local_factor_enrollment_id")
        .map_err(storage)?;
    let current = tx.query_one_raw(statement(
        "SELECT enrollment_id FROM totp_credentials WHERE user_id=$1 AND last_used_step IS NOT NULL",
        vec![user_id.into()],
    )).await.map_err(storage)?;
    let current = current
        .map(|row| row.try_get::<Uuid>("", "enrollment_id"))
        .transpose()
        .map_err(storage)?;
    Ok((authenticated_at, recorded == current))
}

async fn discard<T>(context: Context, error: Error) -> Result<T, Error> {
    // Keep account/session locks, undo any business writes, then commit only
    // private attempt invalidation. An uncertain commit never reports success.
    context
        .tx
        .execute_unprepared("ROLLBACK TO SAVEPOINT browser_link_business")
        .await
        .map_err(storage)?;
    invalidate(&context).await?;
    context.tx.commit().await.map_err(storage)?;
    Err(error)
}

async fn has_verified_address(context: &Context) -> Result<bool, Error> {
    context
        .tx
        .query_one_raw(statement(
            "SELECT EXISTS(SELECT 1 FROM user_emails WHERE user_id=$1 AND is_verified) AS verified",
            vec![context.user_id.into()],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::Unavailable)?
        .try_get("", "verified")
        .map_err(storage)
}
