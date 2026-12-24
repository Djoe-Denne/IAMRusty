//! Restriction-only inheritance. No cookie hint supplies account or factor authority.
use super::{
    hash, statement, unavailable, valid_reference, BrowserChallenge, BrowserOperation,
    BrowserSessionError as Error, PostgresBrowserSessionStore, StateRow,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction};

impl PostgresBrowserSessionStore {
    pub(super) async fn restrict_flow(
        &self,
        tx: &DatabaseTransaction,
        mut row: StateRow,
        guided_existing: bool,
    ) -> Result<StateRow, Error> {
        if guided_existing && !row.guided_existing {
            let changed = tx.execute_raw(statement(
                "UPDATE iam_browser_states SET guided_existing=TRUE WHERE reference_hash=$1 AND issuer=$2",
                vec![row.reference_hash.clone().into(), self.issuer.clone().into()],
            )).await.map_err(unavailable)?;
            if changed.rows_affected() != 1 {
                return Err(Error::Unavailable);
            }
            row.guided_existing = true;
        }
        Ok(row)
    }

    pub(super) async fn guided_session(
        &self,
        tx: &DatabaseTransaction,
        reference: Option<&str>,
    ) -> Result<bool, Error> {
        let Some(reference) = reference else {
            return Ok(false);
        };
        if !valid_reference(reference) {
            return Err(Error::InvalidRequest);
        }
        // Even a stale or terminated retained session may impose this restriction
        // on reauthentication. This read never grants admission or copies identity.
        let row = tx
            .query_one_raw(statement(
                "SELECT guided_existing FROM iam_browser_states
             WHERE reference_hash=$1 AND issuer=$2 AND kind='session'",
                vec![hash(reference).into(), self.issuer.clone().into()],
            ))
            .await
            .map_err(unavailable)?;
        row.map_or(Ok(false), |row| {
            row.try_get("", "guided_existing").map_err(unavailable)
        })
    }

    pub(super) async fn issue_challenge(
        &self,
        operation: BrowserOperation,
        reference: Option<&str>,
        public_jwk: Option<&str>,
        guided_existing: bool,
        session_reference: Option<&str>,
    ) -> Result<BrowserChallenge, Error> {
        if operation == BrowserOperation::EnterpriseStart {
            return self
                .issue_login_challenge(iam_domain::port::browser_session::BrowserLoginBootstrap {
                    operation,
                    public_jwk: public_jwk.ok_or(Error::InvalidRequest)?,
                    generation: None,
                    pending: reference,
                    session: session_reference,
                    guided_existing,
                })
                .await;
        }
        if self.established.is_some() && !operation.uses_pending_reference() {
            return Err(Error::InvalidRequest);
        }
        self.cleanup().await?;
        let tx = self.transaction().await?;
        self.admission_limit(&tx).await?;
        let inherited = self.guided_session(&tx, session_reference).await?;
        let restriction = guided_existing || inherited;
        let (row, flow_reference) = match operation {
            BrowserOperation::EnterpriseStart
            | BrowserOperation::GithubLinkStart
            | BrowserOperation::GithubLinkComplete
            | BrowserOperation::GithubLinkConfirm
            | BrowserOperation::EnterpriseLinkStart
            | BrowserOperation::EnterpriseLinkComplete
            | BrowserOperation::EnterpriseLinkConfirm
            | BrowserOperation::EnterpriseLinkCancel
            | BrowserOperation::EnterpriseTestStart => return Err(Error::InvalidRequest),
            BrowserOperation::Password
            | BrowserOperation::GithubStart
            | BrowserOperation::Signup
            | BrowserOperation::EnterpriseSignupStart
            | BrowserOperation::GithubSignupStart => {
                let (row, reference) = self
                    .start_flow(&tx, reference, public_jwk, operation)
                    .await?;
                (self.restrict_flow(&tx, row, restriction).await?, reference)
            }
            BrowserOperation::Mfa
            | BrowserOperation::SignupComplete
            | BrowserOperation::GithubSignupComplete
            | BrowserOperation::GithubSignupConfirm
            | BrowserOperation::EnterpriseSignupComplete
            | BrowserOperation::EnterpriseSignupConfirm
            | BrowserOperation::EnterpriseSignupCancel
            | BrowserOperation::Complete
            | BrowserOperation::Account
            | BrowserOperation::Authenticator
            | BrowserOperation::StepUp
            | BrowserOperation::Renew
            | BrowserOperation::Logout => {
                if public_jwk.is_some() {
                    return Err(Error::InvalidRequest);
                }
                let reference = reference
                    .filter(|value| valid_reference(value))
                    .ok_or(Error::SessionUnavailable)?;
                (
                    self.locked_state(&tx, &hash(reference), operation).await?,
                    None,
                )
            }
        };
        let challenge = self
            .insert_challenge(&tx, &row, operation, flow_reference)
            .await?;
        tx.commit().await.map_err(unavailable)?;
        Ok(challenge)
    }
}
