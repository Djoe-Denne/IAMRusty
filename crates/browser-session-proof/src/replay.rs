//! Commit-acknowledged consumption on the shared, isolated PostgreSQL ledger.

use crate::{challenge::VerifiedChallenge, BrowserProofError};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use std::time::Duration;

const REPLAY_BUDGET: Duration = Duration::from_millis(200);

/// Connections use only the replay capability, separate from IAM's writer and
/// the replica reader.
pub struct ReplayLedger {
    pool: PgPool,
}

impl ReplayLedger {
    /// Validate trusted configuration and create a bounded lazy pool.
    ///
    /// # Errors
    /// Returns a redacted error if the DSN is invalid, uses the wrong login or
    /// does not require full TLS verification.
    pub fn from_dsn(dsn: &str) -> Result<Self, BrowserProofError> {
        let options = dsn
            .parse::<PgConnectOptions>()
            .map_err(|_| BrowserProofError)?;
        if options.get_username() != "iam_session_replay"
            || !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull)
        {
            return Err(BrowserProofError);
        }
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(REPLAY_BUDGET)
            .connect_lazy_with(options);
        Ok(Self { pool })
    }

    /// Consume a challenge after the application has checked the browser signature.
    ///
    /// Only `Ok(true)` establishes a confirmed committed consumption. An error
    /// can leave the challenge spent. A caller must still check its deadlines.
    ///
    /// # Errors
    /// Returns a redacted error on timeout, DB failure or an ambiguous commit.
    pub async fn consume(
        &self,
        session: &[u8; 32],
        challenge: &VerifiedChallenge,
    ) -> Result<bool, BrowserProofError> {
        tokio::time::timeout(REPLAY_BUDGET, self.commit_consumption(session, challenge))
            .await
            .map_err(|_| BrowserProofError)?
    }

    async fn commit_consumption(
        &self,
        session: &[u8; 32],
        challenge: &VerifiedChallenge,
    ) -> Result<bool, BrowserProofError> {
        let mut transaction = self.pool.begin().await.map_err(|_| BrowserProofError)?;
        let consumed = sqlx::query_scalar("SELECT iam_browser_replay.consume($1, $2, $3)")
            .bind(session.as_slice())
            .bind(challenge.nonce_digest.as_slice())
            .bind(challenge.expires_at)
            .fetch_one(&mut *transaction)
            .await
            .map_err(|_| BrowserProofError)?;
        transaction.commit().await.map_err(|_| BrowserProofError)?;
        Ok(consumed)
    }
}
