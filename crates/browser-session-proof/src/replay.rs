//! Commit-acknowledged consumption on the shared, isolated PostgreSQL ledger.

use crate::{challenge::VerifiedChallenge, BrowserProofError};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use sqlx::{pool::PoolConnection, Postgres};
use std::time::Duration;

const REPLAY_CHECKOUT_BUDGET: Duration = Duration::from_millis(600);
const REPLAY_TRANSACTION_BUDGET: Duration = Duration::from_millis(200);
/// Default replay ledger pool size per worker instance.
pub const DEFAULT_MAX_CONNECTIONS: u32 = 16;
/// Upper safety bound for the replay ledger pool per worker instance.
pub const MAX_ALLOWED_CONNECTIONS: u32 = 64;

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
    /// Validate trusted configuration and create a bounded lazy pool with the
    /// default concurrency cap.
    ///
    /// # Errors
    /// Returns a redacted error if the DSN is invalid, uses the wrong login or
    /// does not require full TLS verification.
    pub fn from_dsn(dsn: &str) -> Result<Self, BrowserProofError> {
        Self::from_dsn_with_max_connections(dsn, DEFAULT_MAX_CONNECTIONS)
    }

    /// Validate trusted configuration and create a bounded lazy pool with an
    /// explicit connection ceiling (`1..=64`).
    ///
    /// # Errors
    /// Returns a redacted error if the DSN is invalid, uses the wrong login,
    /// does not require full TLS verification, or passes an out-of-range pool cap.
    pub fn from_dsn_with_max_connections(
        dsn: &str,
        max_connections: u32,
    ) -> Result<Self, BrowserProofError> {
        if !(1..=MAX_ALLOWED_CONNECTIONS).contains(&max_connections) {
            return Err(BrowserProofError);
        }
        let options = dsn
            .parse::<PgConnectOptions>()
            .map_err(|_| BrowserProofError)?;
        if options.get_username() != "iam_session_replay"
            || !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull)
        {
            return Err(BrowserProofError);
        }
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(REPLAY_CHECKOUT_BUDGET)
            // Startup settings apply to every statement and survive caller cancellation.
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
    /// Connection checkout (including a cold TLS handshake) is separately
    /// bounded so it does not consume the transaction's commit budget.
    ///
    /// # Errors
    /// Returns a redacted error on timeout, DB failure or an ambiguous commit.
    pub async fn consume(
        &self,
        session: &[u8; 32],
        challenge: &VerifiedChallenge,
    ) -> Result<bool, BrowserProofError> {
        let connection = self.pool.acquire().await.map_err(|_| BrowserProofError)?;
        tokio::time::timeout(
            REPLAY_TRANSACTION_BUDGET,
            Self::commit_consumption(connection, session, challenge),
        )
        .await
        .map_err(|_| BrowserProofError)?
    }

    async fn commit_consumption(
        connection: PoolConnection<Postgres>,
        session: &[u8; 32],
        challenge: &VerifiedChallenge,
    ) -> Result<bool, BrowserProofError> {
        // Arm before dispatch; outer Check/lifecycle cancellation still disposes
        // of any checkout whose single-statement autocommit did not finish cleanly.
        let mut checkout = ReplayCheckout {
            connection,
            committed: false,
        };
        let consumed = sqlx::query_scalar("SELECT iam_browser_replay.consume($1, $2, $3)")
            .bind(session.as_slice())
            .bind(challenge.nonce_digest.as_slice())
            .bind(challenge.expires_at)
            .fetch_one(&mut *checkout.connection)
            .await
            .map_err(|_| BrowserProofError)?;
        checkout.committed = true;
        Ok(consumed)
    }
}

#[cfg(test)]
mod tests {
    use super::{ReplayLedger, VerifiedChallenge, MAX_ALLOWED_CONNECTIONS};
    use chrono::{TimeDelta, Utc};
    use std::{net::TcpListener, time::Duration};

    #[tokio::test]
    async fn max_connections_and_dsn_bounds_fail_closed() {
        let valid = "postgres://iam_session_replay@127.0.0.1/ledger?sslmode=verify-full";
        assert!(ReplayLedger::from_dsn(valid).is_ok());
        assert!(ReplayLedger::from_dsn_with_max_connections(valid, 1).is_ok());
        assert!(
            ReplayLedger::from_dsn_with_max_connections(valid, MAX_ALLOWED_CONNECTIONS).is_ok()
        );
        assert!(ReplayLedger::from_dsn_with_max_connections(valid, 0).is_err());
        assert!(
            ReplayLedger::from_dsn_with_max_connections(valid, MAX_ALLOWED_CONNECTIONS + 1)
                .is_err()
        );
        assert!(
            ReplayLedger::from_dsn("postgres://wrong@127.0.0.1/ledger?sslmode=verify-full")
                .is_err()
        );
        assert!(ReplayLedger::from_dsn(
            "postgres://iam_session_replay@127.0.0.1/ledger?sslmode=require"
        )
        .is_err());
    }

    #[tokio::test]
    async fn tls_checkout_has_its_own_deadline_before_the_replay_transaction() {
        // The socket accepts TCP at the kernel level but never answers the TLS
        // negotiation. No transaction or PostgreSQL authentication can begin.
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback TCP listener");
        let port = listener.local_addr().expect("assigned address").port();
        let ledger = ReplayLedger::from_dsn(&format!(
            "postgres://iam_session_replay@127.0.0.1:{port}/ledger?sslmode=verify-full"
        ))
        .expect("replay pool configuration");
        let now = Utc::now();
        let challenge = VerifiedChallenge {
            nonce_digest: [1; 32],
            issued_at: now,
            expires_at: now + TimeDelta::seconds(60),
        };
        let mut result = Box::pin(ledger.consume(&[2; 32], &challenge));

        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut result)
                .await
                .is_err(),
            "TLS checkout should still be pending past the 200 ms transaction budget"
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(2), &mut result)
                .await
                .expect("TLS checkout must have a bounded deadline")
                .is_err(),
            "an unfinished TLS handshake must never claim replay consumption"
        );
        drop(listener);
    }
}
