//! Private, expiring email registration authority. Never replicated to Check.
use super::{
    statement, unavailable, BrowserGrant, BrowserOperation, BrowserSessionError,
    PostgresBrowserSessionStore,
};
use iam_domain::port::browser_session::BrowserSignupClaim;
use sea_orm::ConnectionTrait;
use uuid::Uuid;

impl PostgresBrowserSessionStore {
    pub(super) async fn reserve_registration(
        &self,
        grant: &BrowserGrant,
    ) -> Result<(), BrowserSessionError> {
        if grant.operation != BrowserOperation::Signup {
            return Err(BrowserSessionError::InvalidRequest);
        }
        let tx = self.transaction().await?;
        self.locked_state(&tx, &grant.reference_hash, BrowserOperation::Signup)
            .await?;
        tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='signup_working'
             WHERE reference_hash=$1 AND issuer=$2",
            vec![
                grant.reference_hash.clone().into(),
                self.issuer.clone().into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        // A lost commit acknowledgement must not run registration work.
        tx.commit().await.map_err(unavailable)
    }

    pub(super) async fn record_registration(
        &self,
        grant: &BrowserGrant,
        token: &str,
    ) -> Result<(), BrowserSessionError> {
        if grant.operation != BrowserOperation::Signup || token.is_empty() || token.len() > 8192 {
            return Err(BrowserSessionError::InvalidRequest);
        }
        let tx = self.transaction().await?;
        let changed = tx.execute_raw(statement(
            "UPDATE iam_browser_states SET kind='signup_pending'
             WHERE reference_hash=$1 AND issuer=$2 AND kind='signup_working'
             AND NOT terminated AND expires_at>CURRENT_TIMESTAMP AND idle_expires_at>CURRENT_TIMESTAMP",
            vec![grant.reference_hash.clone().into(), self.issuer.clone().into()],
        )).await.map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_registrations (reference_hash, registration_token) VALUES ($1,$2)",
            vec![grant.reference_hash.clone().into(), token.into()],
        )).await.map_err(unavailable)?;
        tx.commit().await.map_err(unavailable)
    }

    pub(super) async fn claim_registration(
        &self,
        grant: &BrowserGrant,
    ) -> Result<BrowserSignupClaim, BrowserSessionError> {
        if grant.operation != BrowserOperation::SignupComplete {
            return Err(BrowserSessionError::InvalidRequest);
        }
        let tx = self.transaction().await?;
        let state = self
            .locked_state(&tx, &grant.reference_hash, BrowserOperation::SignupComplete)
            .await?;
        let claim_id = Uuid::new_v4();
        let row = tx.query_one_raw(statement(
            "UPDATE iam_browser_registrations SET completion_claim=$2
             WHERE reference_hash=$1 AND completion_claim IS NULL RETURNING registration_token,
                 (SELECT created_at FROM iam_browser_states WHERE reference_hash=$1) AS flow_created_at",
            vec![grant.reference_hash.clone().into(), claim_id.into()],
        )).await.map_err(unavailable)?.ok_or(BrowserSessionError::FlowUnavailable)?;
        let claim = BrowserSignupClaim {
            claim_id,
            registration_token: row.try_get("", "registration_token").map_err(unavailable)?,
            public_jwk: state.public_jwk,
            created_at: row.try_get("", "flow_created_at").map_err(unavailable)?,
        };
        // No domain work may start after an uncertain claim acknowledgement.
        tx.commit().await.map_err(unavailable)?;
        Ok(claim)
    }

    pub(super) async fn settle_registration(
        &self,
        grant: &BrowserGrant,
        claim: &BrowserSignupClaim,
        retry_username: bool,
    ) -> Result<(), BrowserSessionError> {
        if grant.operation != BrowserOperation::SignupComplete {
            return Err(BrowserSessionError::InvalidRequest);
        }
        let tx = self.transaction().await?;
        self.locked_state(&tx, &grant.reference_hash, BrowserOperation::SignupComplete)
            .await?;
        // Both paths retain the original flow/key/generation and primary-clock
        // deadlines. Recovery never clears termination or extends a deadline.
        let predicate = "reference_hash=$1 AND completion_claim=$2 AND registration_token=$3
            AND EXISTS (SELECT 1 FROM iam_browser_states s WHERE s.reference_hash=$1
                AND s.issuer=$4 AND s.kind='signup_pending' AND NOT s.terminated
                AND s.public_jwk=$5 AND s.created_at=$6
                AND s.expires_at>clock_timestamp() AND s.idle_expires_at>clock_timestamp())";
        let sql = if retry_username {
            format!("UPDATE iam_browser_registrations SET completion_claim=NULL WHERE {predicate}")
        } else {
            format!("DELETE FROM iam_browser_registrations WHERE {predicate}")
        };
        let changed = tx
            .execute_raw(statement(
                &sql,
                vec![
                    grant.reference_hash.clone().into(),
                    claim.claim_id.into(),
                    claim.registration_token.clone().into(),
                    self.issuer.clone().into(),
                    claim.public_jwk.clone().into(),
                    claim.created_at.into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(BrowserSessionError::FlowUnavailable);
        }
        if !retry_username {
            tx.execute_raw(statement(
                "UPDATE iam_browser_states SET kind='consumed',terminated=TRUE
                 WHERE reference_hash=$1 AND issuer=$2",
                vec![
                    grant.reference_hash.clone().into(),
                    self.issuer.clone().into(),
                ],
            ))
            .await
            .map_err(unavailable)?;
        }
        // Only a confirmed release permits the caller to advertise username retry.
        tx.commit().await.map_err(unavailable)
    }
}
