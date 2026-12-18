//! Signup uses work admission and its own state kinds, not a Login generation.
//! The admission snapshot and OAuth transaction are both required at commit.
use super::{
    authenticated_outcome, decode_hash, hash, statement, unavailable, valid_reference,
    BrowserGrant, BrowserOperation as Operation, BrowserPasswordOutcome,
    BrowserSessionError as Error, EnterpriseSelection, EnterpriseStart,
    PostgresBrowserSessionStore, Provider, StateRow,
};
use crate::repository::{
    oauth_transaction_write::provider_signup::enterprise as preparation,
    work_connection::SeaOrmWorkConnectionRepository as Work,
};
use iam_domain::{
    entity::oauth_transaction::{ConsumedOAuthTransaction, OAuthOperation},
    port::{
        browser_session::{BrowserSignupMetadata, EnterpriseSignupResult},
        repository::work_connection::WorkConnectionRepository,
    },
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use uuid::Uuid;

struct Attempt {
    state: StateRow,
    provider: Provider,
    connection: Uuid,
    transaction: Uuid,
    target: String,
}

impl PostgresBrowserSessionStore {
    pub(super) async fn verify_retained_signup_session(
        &self,
        reference: &str,
    ) -> Result<(), Error> {
        if !valid_reference(reference) {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        // Serialize with renew/logout. Missing rows, other issuers and pending
        // references are not evidence of an inactive session.
        tx.query_one_raw(statement(
            "SELECT 1 FROM iam_browser_states
             WHERE reference_hash=$1 AND issuer=$2 AND kind='session'
               AND (terminated OR LEAST(expires_at,idle_expires_at)<=clock_timestamp())
             FOR UPDATE",
            vec![hash(reference).into(), self.issuer.as_str().into()],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::FlowUnavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    pub(super) async fn begin_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        selection: EnterpriseSelection,
        return_to: &str,
    ) -> Result<EnterpriseStart, Error> {
        if grant.operation != Operation::EnterpriseSignupStart || grant.user_id.is_some() {
            return Err(Error::FlowUnavailable);
        }
        let catalogue = self
            .work_connections
            .as_ref()
            .ok_or(Error::FlowUnavailable)?;
        let org = Work::new(self.writer.clone())
            .organization_for_entry_reference(selection.entry_digest)
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        let (slot, provider) = catalogue
            .browser_slot(org, selection.connection_id)
            .map_err(|_| Error::FlowUnavailable)?;
        if !catalogue.signup_provider(provider) {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let state = self
            .locked_state(&tx, &grant.reference_hash, grant.operation)
            .await?;
        let admission = Work::capture_entry_admission(&tx, slot, selection.entry_digest)
            .await
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        let snapshot = serde_json::to_string(&admission).map_err(|_| Error::Unavailable)?;
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_work_attempts
             (reference_hash, organization_id, entry_reference_id, connection_id, admission)
             VALUES ($1,$2,$3,$4,$5)",
            vec![
                state.reference_hash.as_str().into(),
                org.into(),
                admission.reference_id.into(),
                selection.connection_id.into(),
                snapshot.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='enterprise_signup_pending',work_bound=TRUE,return_to=$2
             WHERE reference_hash=$1",
            vec![state.reference_hash.as_str().into(), return_to.into()],
        ))
        .await
        .map_err(unavailable)?;
        self.check_state(&state, grant.operation)?;
        let flow_hash = decode_hash(&state.reference_hash).ok_or(Error::Unavailable)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(EnterpriseStart {
            provider: provider.clone(),
            flow_hash,
        })
    }

    async fn signup_admission(
        &self,
        tx: &DatabaseTransaction,
        state: &StateRow,
    ) -> Result<Provider, Error> {
        if state.login_generation.is_some() || state.user_id.is_some() {
            return Err(Error::FlowUnavailable);
        }
        let catalogue = self
            .work_connections
            .as_ref()
            .ok_or(Error::FlowUnavailable)?;
        self.verified_work_provider(tx, state)
            .await?
            .filter(|provider| catalogue.signup_provider(provider))
            .ok_or(Error::FlowUnavailable)
    }

    pub(super) async fn pending_enterprise_signup(
        &self,
        reference: &str,
        flow_hash: [u8; 32],
        provider: &Provider,
    ) -> Result<DatabaseTransaction, Error> {
        if !valid_reference(reference) || decode_hash(&hash(reference)) != Some(flow_hash) {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let row = self.state(&tx, &hash(reference), true).await?;
        if row.kind != "enterprise_signup_pending"
            || self.signup_admission(&tx, &row).await? != *provider
        {
            return Err(Error::FlowUnavailable);
        }
        // The same lifetime and terminal-state conditions apply to cancellation and callback.
        self.check_state(&row, Operation::EnterpriseSignupCancel)?;
        Ok(tx)
    }

    pub(super) async fn stage_enterprise_signup(
        &self,
        reference: &str,
        consumed: &ConsumedOAuthTransaction,
        browser_hash: [u8; 32],
        result: EnterpriseSignupResult,
    ) -> Result<(), Error> {
        if consumed.operation() != &OAuthOperation::Signup {
            return Err(Error::FlowUnavailable);
        }
        let flow_hash = consumed.browser_flow_hash().ok_or(Error::FlowUnavailable)?;
        let tx = self
            .pending_enterprise_signup(reference, flow_hash, consumed.provider())
            .await?;
        let outcome = preparation::stage(&tx, consumed, reference, result).await?;
        let reference_hash = hash(reference);
        let inserted = tx.execute_raw(statement(
            "INSERT INTO iam_browser_signup_transactions (reference_hash,transaction_id,outcome)
             SELECT $1,id,$3 FROM oauth_transactions WHERE id=$2 AND provider=$4 AND operation='signup'
             AND browser_nonce_hash=$5 AND consumed_at IS NOT NULL AND expires_at>clock_timestamp()",
            vec![
                reference_hash.as_str().into(), consumed.id().into(), outcome.into(),
                consumed.provider().as_str().into(), browser_hash.to_vec().into(),
            ],
        )).await.map_err(unavailable)?;
        if inserted.rows_affected() != 1 {
            return Err(Error::FlowUnavailable);
        }
        let kind = if outcome == "ready" {
            "enterprise_signup_ready"
        } else {
            "enterprise_signup_failed"
        };
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind=$2,guided_existing=guided_existing OR $3
             WHERE reference_hash=$1",
            vec![
                reference_hash.into(),
                kind.into(),
                (outcome == "occupied").into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    async fn signup_attempt(
        &self,
        tx: &DatabaseTransaction,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<Attempt, Error> {
        if !valid_reference(reference) || hash(reference) != grant.reference_hash {
            return Err(Error::FlowUnavailable);
        }
        let state = self
            .locked_state(tx, &grant.reference_hash, grant.operation)
            .await?;
        let provider = self.signup_admission(tx, &state).await?;
        let row = tx
            .query_one_raw(statement(
                "SELECT o.id,s.outcome,b.return_to,w.connection_id FROM iam_browser_signup_transactions s
             JOIN iam_browser_states b USING(reference_hash)
             JOIN iam_browser_work_attempts w USING(reference_hash)
             JOIN oauth_transactions o ON o.id=s.transaction_id
             WHERE s.reference_hash=$1 AND o.browser_nonce_hash=$2 AND o.provider=$3
             AND o.operation='signup' AND o.consumed_at IS NOT NULL
             AND o.expires_at>clock_timestamp() FOR UPDATE OF o",
                vec![
                    grant.reference_hash.as_str().into(),
                    browser_hash.to_vec().into(),
                    provider.as_str().into(),
                ],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(Error::FlowUnavailable)?;
        let outcome: String = row.try_get("", "outcome").map_err(unavailable)?;
        match outcome.as_str() {
            "ready" if state.kind != "enterprise_signup_failed" => Ok(Attempt {
                state,
                provider,
                connection: row.try_get("", "connection_id").map_err(unavailable)?,
                transaction: row.try_get("", "id").map_err(unavailable)?,
                target: row.try_get("", "return_to").map_err(unavailable)?,
            }),
            "linked" => Err(Error::ProviderSignInRequired),
            "occupied" => Err(Error::ExistingAccount),
            "cancelled" => Err(Error::ProviderCancelled),
            "rejected" => Err(Error::ProviderAuthenticationFailed),
            "unavailable" => Err(Error::Unavailable),
            _ => Err(Error::FlowUnavailable),
        }
    }

    pub(super) async fn preview_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
    ) -> Result<BrowserSignupMetadata, Error> {
        if grant.operation != Operation::EnterpriseSignupComplete {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let attempt = self
            .signup_attempt(&tx, grant, reference, browser_hash)
            .await?;
        let profile =
            match preparation::load(&tx, attempt.transaction, reference, &attempt.provider).await {
                Err(Error::ExistingAccount) => {
                    return guide_existing(tx, grant, attempt.transaction).await
                }
                other => other?,
            };
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='enterprise_signup_preview' WHERE reference_hash=$1",
            vec![grant.reference_hash.as_str().into()],
        )).await.map_err(unavailable)?;
        self.check_state(&attempt.state, grant.operation)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(BrowserSignupMetadata {
            username_suggestion: profile.username,
            email: profile.email,
        })
    }

    pub(super) async fn finalize_enterprise_signup(
        &self,
        grant: &BrowserGrant,
        reference: &str,
        browser_hash: [u8; 32],
        username: String,
        email: Option<String>,
    ) -> Result<BrowserPasswordOutcome, Error> {
        if grant.operation != Operation::EnterpriseSignupConfirm {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let attempt = self
            .signup_attempt(&tx, grant, reference, browser_hash)
            .await?;
        // A unique-address race aborts the PostgreSQL statement. Keep only the
        // navigation restriction, never a partial account, on that branch.
        tx.execute_unprepared("SAVEPOINT enterprise_signup_account")
            .await
            .map_err(unavailable)?;
        let create = async {
            let profile =
                preparation::load(&tx, attempt.transaction, reference, &attempt.provider).await?;
            preparation::create_account(
                &tx,
                &self.issuer,
                &attempt.provider,
                attempt.connection,
                profile,
                &username,
                email,
            )
            .await
        }
        .await;
        let user = match create {
            Err(Error::ExistingAccount) => {
                tx.execute_unprepared("ROLLBACK TO SAVEPOINT enterprise_signup_account")
                    .await
                    .map_err(unavailable)?;
                return guide_existing(tx, grant, attempt.transaction).await;
            }
            other => other?,
        };
        let (session, expires) = self
            .insert_session(&tx, &attempt.state, user, 0, &attempt.target)
            .await?;
        // The reference is locked, but its deadline can pass while account
        // or session writes wait. Test it again in the final writer statement.
        let cleared = tx
            .execute_raw(statement(
                "UPDATE oauth_transactions SET preparation_digest=NULL,preparation_payload=NULL
             WHERE id=$1 AND expires_at>clock_timestamp() AND preparation_digest IS NOT NULL
             AND EXISTS (SELECT 1 FROM iam_browser_work_attempts w
                 JOIN iam_work_signin_references r ON r.organization_id=w.organization_id
                     AND r.id=w.entry_reference_id
                 WHERE w.reference_hash=$2 AND r.revoked_at IS NULL
                     AND r.expires_at>EXTRACT(EPOCH FROM clock_timestamp()))",
                vec![
                    attempt.transaction.into(),
                    grant.reference_hash.as_str().into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        if cleared.rows_affected() != 1 {
            return Err(Error::FlowUnavailable);
        }
        self.check_state(&attempt.state, grant.operation)?;
        tx.commit().await.map_err(unavailable)?;
        Ok(authenticated_outcome(
            session,
            expires,
            user,
            &attempt.target,
            None,
        ))
    }

    pub(super) async fn discard_enterprise_signup(
        &self,
        grant: &BrowserGrant,
    ) -> Result<(), Error> {
        if grant.operation != Operation::EnterpriseSignupCancel {
            return Err(Error::FlowUnavailable);
        }
        let tx = self.transaction().await?;
        let state = self
            .locked_state(&tx, &grant.reference_hash, grant.operation)
            .await?;
        tx.execute_raw(statement(
            "UPDATE oauth_transactions SET preparation_digest=NULL,preparation_payload=NULL
             WHERE operation='signup' AND id=(SELECT transaction_id FROM iam_browser_signup_transactions
             WHERE reference_hash=$1)",
            vec![state.reference_hash.as_str().into()],
        )).await.map_err(unavailable)?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='consumed',terminated=TRUE WHERE reference_hash=$1",
            vec![state.reference_hash.into()],
        ))
        .await
        .map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }
}

async fn guide_existing<T>(
    tx: DatabaseTransaction,
    grant: &BrowserGrant,
    id: Uuid,
) -> Result<T, Error> {
    tx.execute_raw(statement(
        "WITH cleared AS (
             UPDATE oauth_transactions SET preparation_digest=NULL,preparation_payload=NULL
             WHERE id=$2 AND operation='signup'
         )
         UPDATE iam_browser_states SET guided_existing=TRUE,kind='consumed' WHERE reference_hash=$1",
        vec![grant.reference_hash.as_str().into(), id.into()],
    ))
    .await
    .map_err(unavailable)?;
    tx.commit().await.map_err(unavailable)?;
    Err(Error::ExistingAccount)
}
