//! Commit-acknowledged consumption on the shared, isolated PostgreSQL ledger.

use crate::{challenge::VerifiedChallenge, BrowserProofError};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use sqlx::{pool::PoolConnection, Connection as _, Postgres};
use std::time::Duration;

const REPLAY_BUDGET: Duration = Duration::from_millis(200);

/// An interrupted checkout must never enter `SQLx`'s unbounded return/ping path.
///
/// `SQLx` 0.9.1's close-on-drop retains the pool permit during graceful disposal
/// and force-drops the connection after five seconds. No detached replacement
/// or unbounded cleanup task is created here.
struct ReplayCheckout {
    connection: PoolConnection<Postgres>,
    committed: bool,
}

impl Drop for ReplayCheckout {
    fn drop(&mut self) {
        if !self.committed {
            self.connection.close_on_drop();
        }
    }
}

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
            // Startup settings cover BEGIN too, and survive caller cancellation.
            .connect_lazy_with(options.options([
                ("statement_timeout", "150ms"),
                ("lock_timeout", "100ms"),
                ("idle_in_transaction_session_timeout", "200ms"),
            ]));
        Ok(Self { pool })
    }

    /// Consume a challenge after the application has checked the browser signature.
    ///
    /// Only `Ok(true)` establishes a confirmed committed consumption. An error
    /// can leave the challenge spent: refuse and reconcile using a fresh proof,
    /// never retry an ambiguous commit as a successful consumption. A caller
    /// must still check its deadlines.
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
        let connection = self.pool.acquire().await.map_err(|_| BrowserProofError)?;
        // Arm synchronously before the next await, including BEGIN. The guard
        // also runs when a shorter outer Check/lifecycle deadline drops us.
        let mut checkout = ReplayCheckout {
            connection,
            committed: false,
        };
        let mut transaction = checkout
            .connection
            .begin()
            .await
            .map_err(|_| BrowserProofError)?;
        let consumed = sqlx::query_scalar("SELECT iam_browser_replay.consume($1, $2, $3)")
            .bind(session.as_slice())
            .bind(challenge.nonce_digest.as_slice())
            .bind(challenge.expires_at)
            .fetch_one(&mut *transaction)
            .await
            .map_err(|_| BrowserProofError)?;
        transaction.commit().await.map_err(|_| BrowserProofError)?;
        checkout.committed = true;
        Ok(consumed)
    }
}
