//! PostgreSQL is the shared consumption authority across replicas.

pub mod administration;
mod claims;
mod openldap_runs;
mod outbox;
mod publication;

pub use openldap_runs::{OpenLdapAttempt, OpenLdapWork, RunOutcome, RunReport};
pub use outbox::RevisionClaim;

use async_trait::async_trait;
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;
use work_connect_domain::{port::repository::TransactionRepository, Failure, Transaction};

/// Shared writer pool for independent proof and provisioning repositories.
#[derive(Clone)]
pub struct Store(PgPool);

impl Store {
    /// Share the writer with the standard `RustyCog` readiness check.
    #[must_use]
    pub fn readiness_connection(&self) -> sea_orm::DatabaseConnection {
        sea_orm::SqlxPostgresConnector::from_sqlx_postgres_pool(self.0.clone())
    }

    /// # Errors
    /// Refuses to serve without a usable writer and schema.
    pub async fn connect(url: &str) -> Result<Self, Failure> {
        let options = url.parse().map_err(|_| Failure::Unavailable)?;
        let pool = PgPoolOptions::new()
            .max_connections(12)
            .acquire_timeout(Duration::from_secs(3))
            .connect_with(rustycog::db::runtime_postgres_options(options))
            .await
            .map_err(|_| Failure::Unavailable)?;
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&pool)
            .await
            .map_err(|_| Failure::Unavailable)?;
        Ok(Self(pool))
    }

    /// Delete one bounded batch, including abandoned logins and expired
    /// replay reservations. The same writer clock governs redemption.
    ///
    /// # Errors
    /// Returns [`Failure::Unavailable`] if the writer cannot finish the batch.
    pub async fn expire_proofs(&self) -> Result<u64, Failure> {
        sqlx::query(
            "DELETE FROM work_connect_proofs WHERE id IN
             (SELECT id FROM work_connect_proofs WHERE expires_at <= now()
              ORDER BY expires_at, id LIMIT 32 FOR UPDATE SKIP LOCKED)",
        )
        .execute(&self.0)
        .await
        .map(|result| result.rows_affected())
        .map_err(|_| Failure::Unavailable)
    }

    // Reserve all assertion and response IDs in one transaction. Nothing is
    // released to the relying party before the transaction commits.
    pub(crate) async fn reserve(&self, keys: Vec<(String, i64)>) -> Result<(), Failure> {
        if keys.is_empty() {
            return Err(Failure::Denied);
        }
        let mut tx = self.0.begin().await.map_err(|_| Failure::Unavailable)?;
        for (key, deadline) in keys {
            let result = sqlx::query(
                "INSERT INTO work_connect_proofs (id, expires_at)
                VALUES ($1, to_timestamp($2::bigint)) ON CONFLICT DO NOTHING",
            )
            .bind(key)
            .bind(deadline)
            .execute(&mut *tx)
            .await
            .map_err(|_| Failure::Unavailable)?;
            if result.rows_affected() != 1 {
                return Err(Failure::Denied);
            }
        }
        tx.commit().await.map_err(|_| Failure::Unavailable)
    }
}

#[async_trait]
impl TransactionRepository for Store {
    async fn insert(&self, key: &str, value: Transaction) -> Result<(), Failure> {
        let ttl = match &value {
            Transaction::Pending { .. } => 300_i32,
            Transaction::Approved { .. } => 60,
        };
        let payload = serde_json::to_string(&value).map_err(|_| Failure::Unavailable)?;
        sqlx::query(
            "WITH expired AS (
            DELETE FROM work_connect_proofs WHERE id IN
            (SELECT id FROM work_connect_proofs WHERE expires_at <= now()
             ORDER BY expires_at LIMIT 32 FOR UPDATE SKIP LOCKED))
            INSERT INTO work_connect_proofs (id, payload, expires_at)
            VALUES ($1, $2, now() + $3::integer * interval '1 second')",
        )
        .bind(key)
        .bind(payload)
        .bind(ttl)
        .execute(&self.0)
        .await
        .map_err(|_| Failure::Unavailable)?;
        Ok(())
    }

    async fn take(&self, key: &str) -> Result<Transaction, Failure> {
        let raw: String = sqlx::query_scalar("DELETE FROM work_connect_proofs
            WHERE id = $1 AND payload IS NOT NULL AND expires_at > clock_timestamp() RETURNING payload")
            .bind(key).fetch_optional(&self.0).await.map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::Denied)?;
        serde_json::from_str(&raw).map_err(|_| Failure::Unavailable)
    }
}
