//! Signup preparation and first browser session share one authoritative writer.
use super::{
    authenticated_outcome, decode_hash, hash, statement, unavailable, valid_reference,
    PostgresBrowserSessionStore, StateRow,
};
use crate::repository::oauth_transaction_write::provider_signup::browser;
use chrono::Utc;
use iam_domain::{
    entity::oauth_transaction::{ConsumedOAuthTransaction, OAuthOperation},
    port::{
        browser_session::{
            BrowserGrant, BrowserOperation, BrowserPasswordOutcome, BrowserSessionError as Error,
            BrowserSignupMetadata, BrowserSignupProviderResult,
        },
        repository::oauth_transaction_repository::ProviderSignupError,
    },
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

const fn signup_error(error: &ProviderSignupError) -> Error {
    match error {
        ProviderSignupError::Linked => Error::ProviderSignInRequired,
        ProviderSignupError::Occupied => Error::ExistingAccount,
        ProviderSignupError::MissingEmail | ProviderSignupError::InvalidUsername => {
            Error::InvalidRequest
        }
        ProviderSignupError::InvalidPreparation | ProviderSignupError::Conflict => {
            Error::FlowUnavailable
        }
        ProviderSignupError::Authentication => Error::ProviderAuthenticationFailed,
        ProviderSignupError::Storage => Error::Unavailable,
    }
}

fn pending(row: &StateRow) -> Result<(), Error> {
    if row.kind != "github_signup_pending"
        || row.terminated
        || row.expires_at <= Utc::now()
        || row.idle_expires_at <= Utc::now()
    {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}

async fn record_signup_status(
    tx: &DatabaseTransaction,
    reference_hash: &str,
    id: Uuid,
    browser_hash: [u8; 32],
    outcome: &str,
) -> Result<(), Error> {
    let inserted = tx.execute_raw(statement(
        "INSERT INTO iam_browser_signup_transactions (reference_hash,transaction_id,outcome)
         SELECT $1,id,$3 FROM oauth_transactions WHERE id=$2 AND provider='github' AND operation='signup'
         AND browser_nonce_hash=$4 AND consumed_at IS NOT NULL AND expires_at>clock_timestamp()",
        vec![reference_hash.into(), id.into(), outcome.into(), browser_hash.to_vec().into()],
    )).await.map_err(unavailable)?;
    if inserted.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    let kind = if outcome == "ready" {
        "github_signup_ready"
    } else {
        "github_signup_failed"
    };
    tx.execute_raw(statement(
        "UPDATE iam_browser_states SET kind=$2 WHERE reference_hash=$1",
        vec![reference_hash.into(), kind.into()],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}

impl PostgresBrowserSessionStore {
    pub(super) async fn begin_github_signup(
        &self,
        grant: &BrowserGrant,
        return_to: &str,
    ) -> Result<[u8; 32], Error> {
        if grant.operation != BrowserOperation::GithubSignupStart {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self
            .locked_state(&tx, &grant.reference_hash, grant.operation)
            .await?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='github_signup_pending',return_to=$2 WHERE reference_hash=$1",
            vec![row.reference_hash.clone().into(), return_to.into()],
        )).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        decode_hash(&row.reference_hash).ok_or(Error::Unavailable)
    }

    pub(super) async fn check_github_signup(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
    ) -> Result<(), Error> {
        if !valid_reference(reference) || decode_hash(&hash(reference)) != Some(flow_hash) {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        pending(&self.state(&tx, &hash(reference), false).await?)?;
        tx.commit().await.map_err(unavailable)
    }

    pub(super) async fn record_github_signup_result(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        result: BrowserSignupProviderResult,
    ) -> Result<(), Error> {
        if consumed.provider().as_str() != "github"
            || consumed.operation() != &OAuthOperation::Signup
        {
            return Err(Error::FlowUnavailable);
        }
        let flow_hash = consumed.browser_flow_hash().ok_or(Error::FlowUnavailable)?;
        self.check_github_signup(reference, flow_hash).await?;
        let tx = self.transaction().await?;
        let row = self.state(&tx, &hash(reference), true).await?;
        pending(&row)?;
        let outcome = match result {
            BrowserSignupProviderResult::Authenticated(authentication) => {
                match browser::prepare(&tx, consumed.id(), reference, browser_hash, authentication)
                    .await
                {
                    Ok(()) => "ready",
                    Err(ProviderSignupError::Linked) => "linked",
                    Err(ProviderSignupError::Occupied) => "occupied",
                    Err(ProviderSignupError::Authentication) => "rejected",
                    Err(_) => return Err(Error::Unavailable),
                }
            }
            BrowserSignupProviderResult::Cancelled => "cancelled",
            BrowserSignupProviderResult::Rejected => "rejected",
            BrowserSignupProviderResult::Unavailable => "unavailable",
        };
        record_signup_status(
            &tx,
            &row.reference_hash,
            consumed.id(),
            browser_hash,
            outcome,
        )
        .await?;
        tx.commit().await.map_err(unavailable)
    }

    async fn signup_transaction(
        &self,
        tx: &DatabaseTransaction,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<(StateRow, Uuid), Error> {
        if !valid_reference(reference)
            || hash(reference) != grant.reference_hash
            || !matches!(
                grant.operation,
                BrowserOperation::GithubSignupComplete | BrowserOperation::GithubSignupConfirm
            )
        {
            return Err(Error::FlowUnavailable);
        }
        let state = self
            .locked_state(tx, &grant.reference_hash, grant.operation)
            .await?;
        let row = tx
            .query_one_raw(statement(
                "SELECT s.transaction_id,s.outcome FROM iam_browser_signup_transactions s
             JOIN oauth_transactions o ON o.id=s.transaction_id WHERE s.reference_hash=$1
             AND o.browser_nonce_hash=$2 AND o.provider='github' AND o.operation='signup'
             AND o.consumed_at IS NOT NULL AND o.expires_at>clock_timestamp() FOR UPDATE OF o",
                vec![
                    state.reference_hash.clone().into(),
                    browser_hash.to_vec().into(),
                ],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        let outcome: String = row.try_get("", "outcome").map_err(unavailable)?;
        let expected_kind = if outcome == "ready" {
            "github_signup_ready"
        } else {
            "github_signup_failed"
        };
        if state.kind != expected_kind {
            return Err(Error::Unavailable);
        }
        match outcome.as_str() {
            "ready" => Ok((
                state,
                row.try_get("", "transaction_id").map_err(unavailable)?,
            )),
            "linked" => Err(Error::ProviderSignInRequired),
            "occupied" => Err(Error::ExistingAccount),
            "cancelled" => Err(Error::ProviderCancelled),
            "rejected" => Err(Error::ProviderAuthenticationFailed),
            "unavailable" => Err(Error::Unavailable),
            _ => Err(Error::FlowUnavailable),
        }
    }

    pub(super) async fn read_github_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, Error> {
        let tx = self.transaction().await?;
        let (row, id) = self
            .signup_transaction(&tx, grant, reference, browser_hash)
            .await?;
        let metadata = browser::metadata(&tx, id, reference, browser_hash)
            .await
            .map_err(|error| signup_error(&error))?;
        self.check_state(&row, grant.operation)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(metadata)
    }

    pub(super) async fn finalize_github_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, Error> {
        if grant.operation != BrowserOperation::GithubSignupConfirm {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let (row, id) = self
            .signup_transaction(&tx, grant, reference, browser_hash)
            .await?;
        let user_id = browser::confirm(
            &tx,
            browser::Confirmation {
                id,
                reference,
                browser_hash,
                username: &username,
                manual_email: email,
                issuer: &self.issuer,
            },
        )
        .await
        .map_err(|error| signup_error(&error))?;
        let target = tx
            .query_one_raw(statement(
                "SELECT return_to FROM iam_browser_states WHERE reference_hash=$1",
                vec![row.reference_hash.clone().into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(Error::Unavailable)?
            .try_get::<String>("", "return_to")
            .map_err(unavailable)?;
        let (session, expires_at) = self.insert_session(&tx, &row, user_id, 0, &target).await?;
        self.check_state(&row, grant.operation)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            session, expires_at, user_id, &target, None,
        ))
    }
}
