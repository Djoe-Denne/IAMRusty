use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use browser_session_proof::{
    challenge::{ChallengeKey, SessionBinding},
    reference::session_digest,
    replay::ReplayLedger,
    verify_established_browser_proof, BrowserPublicKey,
};
use chrono::{DateTime, Utc};
use iam_domain::port::browser_session::{BrowserGrant, BrowserOperation, BrowserSessionError};
use sea_orm::ConnectionTrait as _;
use uuid::Uuid;

use super::{hash, read_epoch, statement, unavailable, PostgresBrowserSessionStore, StateRow};

pub(super) struct EstablishedLifecycle {
    key: ChallengeKey,
    ledger: ReplayLedger,
}

impl EstablishedLifecycle {
    pub(super) fn configure(
        secret: &str,
        generation: Uuid,
        replay_dsn: &str,
    ) -> Result<Self, &'static str> {
        let secret = URL_SAFE_NO_PAD
            .decode(secret)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or("invalid browser challenge key")?;
        if generation.is_nil() {
            return Err("invalid browser challenge generation");
        }
        let ledger = ReplayLedger::from_dsn(replay_dsn).map_err(|_| "invalid replay DSN")?;
        Ok(Self {
            key: ChallengeKey::new(secret, *generation.as_bytes()),
            ledger,
        })
    }

    pub(super) async fn apply(
        &self,
        store: &PostgresBrowserSessionStore,
        operation: BrowserOperation,
        reference: &str,
        signed: &str,
    ) -> Result<(), BrowserSessionError> {
        if !matches!(
            operation,
            BrowserOperation::Renew | BrowserOperation::Logout
        ) {
            return Err(BrowserSessionError::InvalidRequest);
        }
        let (grant, deadline) = self.authorize(store, operation, reference, signed).await?;
        if operation == BrowserOperation::Renew {
            store.touch_session(&grant, Some(deadline)).await
        } else {
            terminate(store, &grant, deadline).await
        }
    }

    pub(super) async fn authorize(
        &self,
        store: &PostgresBrowserSessionStore,
        operation: BrowserOperation,
        reference: &str,
        signed: &str,
    ) -> Result<(BrowserGrant, DateTime<Utc>), BrowserSessionError> {
        let digest =
            session_digest(reference).map_err(|_| BrowserSessionError::SessionUnavailable)?;
        let tx = store.transaction().await?;
        let row = store.state(&tx, &hash(reference), false).await?;
        if operation == BrowserOperation::Logout {
            logout_state(store, &row)?;
        } else {
            store.check_state(&row, operation)?;
        }
        // Never hold the IAM transaction or its locks across the replay write.
        tx.commit().await.map_err(unavailable)?;

        let key = BrowserPublicKey::parse(&row.public_jwk)
            .map_err(|_| BrowserSessionError::Unavailable)?;
        let thumbprint = key
            .thumbprint_digest()
            .map_err(|_| BrowserSessionError::Unavailable)?;
        let raw_epoch = row
            .auth_epoch
            .as_deref()
            .ok_or(BrowserSessionError::Unavailable)?;
        let epoch = read_epoch(raw_epoch).map_err(unavailable)?;
        let uri = format!("{}/iam/api/browser/{}", store.origin, operation.route());
        let binding = SessionBinding {
            session_digest: &digest,
            auth_epoch: epoch,
            key_thumbprint: &thumbprint,
            operation: operation.name(),
            method: operation.method(),
            uri: &uri,
        };
        let challenge =
            verify_established_browser_proof(signed, &key, &self.key, &binding, Utc::now())
                .map_err(|_| BrowserSessionError::SessionUnavailable)?;
        if !self
            .ledger
            .consume(&digest, &challenge)
            .await
            .map_err(|_| BrowserSessionError::Unavailable)?
        {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        let now = Utc::now();
        if now < challenge.issued_at || now >= challenge.expires_at {
            return Err(BrowserSessionError::SessionUnavailable);
        }
        Ok((
            BrowserGrant {
                reference_hash: row.reference_hash,
                operation,
                user_id: row.user_id,
            },
            challenge.expires_at,
        ))
    }
}

fn logout_state(
    store: &PostgresBrowserSessionStore,
    row: &StateRow,
) -> Result<(), BrowserSessionError> {
    if row.kind != "session"
        || row.issuer != store.issuer
        || row.user_id.is_none()
        || Utc::now() >= row.expires_at
    {
        return Err(BrowserSessionError::SessionUnavailable);
    }
    Ok(())
}

async fn terminate(
    store: &PostgresBrowserSessionStore,
    grant: &BrowserGrant,
    deadline: DateTime<Utc>,
) -> Result<(), BrowserSessionError> {
    let tx = store.transaction().await?;
    let row = store.state(&tx, &grant.reference_hash, true).await?;
    logout_state(store, &row)?;
    if row.user_id != grant.user_id || Utc::now() >= deadline {
        return Err(BrowserSessionError::SessionUnavailable);
    }
    if !row.terminated {
        let changed = tx
            .execute_raw(statement(
                "UPDATE iam_browser_states SET terminated=TRUE
                 WHERE reference_hash=$1 AND NOT terminated
                   AND clock_timestamp() < LEAST(expires_at, $2)",
                vec![row.reference_hash.into(), deadline.into()],
            ))
            .await
            .map_err(unavailable)?;
        if changed.rows_affected() != 1 {
            return Err(BrowserSessionError::SessionUnavailable);
        }
    }
    tx.commit().await.map_err(unavailable)
}
