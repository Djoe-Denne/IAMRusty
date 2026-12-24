//! Primary-store browser admission fallback and replication checkpoint writer.

use async_trait::async_trait;
use iam_domain::port::session_fallback::{
    BrowserSessionView, ReservedCompletion, ReservedSessionChecker,
};
use rustycog::http::SessionLivenessError;
use sea_orm::sqlx::{
    self,
    pool::PoolConnection,
    postgres::{PgArguments, PgRow},
    query::Query,
    Connection, FromRow as _, PgPool, Postgres, Row as _,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::time::timeout_at;
use uuid::Uuid;

use super::authentication_session::read_epoch;
/// Writes replication checkpoints on the authoritative primary connection.
#[derive(Clone)]
pub struct SeaOrmSessionCheckpointWriter {
    db: Arc<DatabaseConnection>,
}

impl SeaOrmSessionCheckpointWriter {
    /// Bind the marker writer to the primary connection.
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Persist a marker on the same writer and in the same stream as account epochs.
    ///
    /// # Errors
    ///
    /// Returns a database error when the writer cannot commit the marker.
    pub async fn write_checkpoint(&self, challenge: Uuid) -> Result<bool, sea_orm::DbErr> {
        let tx = self.db.begin().await?;
        // All IAM instances sharing this writer use this transaction-scoped lock.
        // Contention refuses the probe instead of queuing marker writes.
        let locked = tx.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT pg_try_advisory_xact_lock(20847615, 317) AND NOT pg_is_in_recovery() AS acquired"))
            .await?
            .ok_or_else(|| sea_orm::DbErr::Custom("missing checkpoint lock result".into()))?
            .try_get::<bool>("", "acquired")?;
        if !locked {
            tx.rollback().await?;
            return Ok(false);
        }
        let inserted = tx
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "WITH added AS (
                INSERT INTO public.iam_session_liveness_checkpoints (challenge)
                VALUES ($1) ON CONFLICT DO NOTHING RETURNING challenge
             )
             INSERT INTO public.iam_session_liveness_checkpoint_queue (challenge)
             SELECT challenge FROM added",
                [challenge.into()],
            ))
            .await?;
        if inserted.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.execute_unprepared(
            "WITH retired AS (
                SELECT challenge FROM public.iam_session_liveness_checkpoint_queue
                ORDER BY sequence DESC OFFSET 128
             )
             DELETE FROM public.iam_session_liveness_checkpoints
             WHERE challenge IN (SELECT challenge FROM retired)",
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}

/// PostgreSQL adapter for an independently bounded authoritative writer pool.
pub struct PostgresReservedSessionChecker {
    pool: PgPool,
    writer: WriterIdentity,
    statement_limit: Duration,
    cleanup_reserve: Duration,
    quarantined: Mutex<Vec<PoolConnection<Postgres>>>,
}

type WriterIdentity = (bool, String, i32, String, String);
const WRITER_IDENTITY: &str = "SELECT pg_is_in_recovery(), host(inet_server_addr()), \
    inet_server_port(), current_database()::text, \
    extract(epoch FROM pg_postmaster_start_time())::text";
const BROWSER_LOOKUP: &str = "
    SELECT pg_is_in_recovery(), host(inet_server_addr()), inet_server_port(),
           current_database()::text, extract(epoch FROM pg_postmaster_start_time())::text,
           s.issuer, s.user_id, s.auth_epoch, s.public_jwk, s.expires_at, s.idle_expires_at,
           s.step_up_verified_at
    FROM (SELECT 1) anchor
    LEFT JOIN public.iam_browser_session_admission s
      ON s.reference_hash = $1 AND s.issuer = $2 AND s.expires_at > statement_timestamp()
         AND ($3::boolean OR (
             NOT s.terminated AND s.idle_expires_at > statement_timestamp()
             AND EXISTS (SELECT 1 FROM public.iam_session_liveness_epochs e
                         WHERE e.subject = s.user_id AND e.auth_epoch = s.auth_epoch)
         ))";

impl PostgresReservedSessionChecker {
    /// Bind the reserved lane to the ordinary writer's observed primary instance.
    ///
    /// # Errors
    ///
    /// Returns an error if either pool is unavailable or the writer identity differs.
    pub async fn new(
        ordinary: &PgPool,
        pool: PgPool,
        statement_limit: Duration,
        cleanup_reserve: Duration,
        startup_budget: Duration,
    ) -> Result<Self, &'static str> {
        let matches = timeout_at((Instant::now() + startup_budget).into(), async {
            let ordinary = sqlx::query_as::<_, WriterIdentity>(WRITER_IDENTITY)
                .fetch_one(ordinary)
                .await?;
            let reserved = sqlx::query_as::<_, WriterIdentity>(WRITER_IDENTITY)
                .fetch_one(&pool)
                .await?;
            Ok::<_, sqlx::Error>((ordinary, reserved))
        })
        .await;
        let Ok(Ok((writer, reserved))) = matches else {
            return Err("reserved session fallback writer unavailable");
        };
        if writer.0 || writer != reserved {
            return Err("reserved session fallback must use the ordinary primary instance");
        }
        Ok(Self {
            pool,
            writer,
            statement_limit,
            cleanup_reserve,
            quarantined: Mutex::new(Vec::new()),
        })
    }
}

// A checkout defaults to quarantine. The driver must not return it to the
// pool asynchronously after an ambiguous result, cancellation or panic.
struct ReservedCheckout<'a> {
    connection: Option<PoolConnection<Postgres>>,
    quarantine: &'a Mutex<Vec<PoolConnection<Postgres>>>,
}

impl Drop for ReservedCheckout<'_> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            self.quarantine
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(connection);
        }
    }
}

#[async_trait]
impl ReservedSessionChecker for PostgresReservedSessionChecker {
    async fn lookup_browser_reserved(
        &self,
        issuer: &str,
        digest: &str,
        confirming_logout: bool,
        deadline: Instant,
    ) -> ReservedCompletion<BrowserSessionView> {
        let statement = sqlx::query(BROWSER_LOOKUP)
            .bind(digest)
            .bind(issuer)
            .bind(confirming_logout);
        self.run_read(statement, deadline)
            .await
            .and_then(|row| browser_view(&row))
    }
}

fn reserved_decode_error(_: sqlx::Error) -> SessionLivenessError {
    SessionLivenessError::unavailable("invalid reserved session read")
}

fn browser_view(row: &PgRow) -> Result<BrowserSessionView, SessionLivenessError> {
    let user_id: Option<Uuid> = row.try_get("user_id").map_err(reserved_decode_error)?;
    let user_id = user_id.ok_or(SessionLivenessError::Revoked)?;
    let epoch = row.try_get("auth_epoch").map_err(reserved_decode_error)?;
    let auth_epoch = read_epoch(epoch)
        .map_err(|_| SessionLivenessError::unavailable("stored epoch is invalid"))?;
    Ok(BrowserSessionView {
        user_id,
        auth_epoch,
        issuer: row.try_get("issuer").map_err(reserved_decode_error)?,
        public_jwk: row.try_get("public_jwk").map_err(reserved_decode_error)?,
        expires_at: row.try_get("expires_at").map_err(reserved_decode_error)?,
        idle_expires_at: row
            .try_get("idle_expires_at")
            .map_err(reserved_decode_error)?,
        step_up_verified_at: row
            .try_get("step_up_verified_at")
            .map_err(reserved_decode_error)?,
    })
}

impl PostgresReservedSessionChecker {
    async fn run_read(
        &self,
        statement: Query<'_, Postgres, PgArguments>,
        deadline: Instant,
    ) -> ReservedCompletion<PgRow> {
        let Some(work_end) = deadline.checked_sub(self.cleanup_reserve) else {
            return ReservedCompletion::NotDispatched;
        };
        if Instant::now() >= work_end {
            return ReservedCompletion::NotDispatched;
        }
        let connection = match timeout_at(work_end.into(), self.pool.acquire()).await {
            Ok(Ok(connection)) => connection,
            // Neither the lookup nor timeout-setting SQL was dispatched.
            Err(_) | Ok(Err(sqlx::Error::PoolTimedOut)) => {
                return ReservedCompletion::NotDispatched
            }
            Ok(Err(_)) => return ReservedCompletion::Unconfirmed,
        };
        let mut checkout = ReservedCheckout {
            connection: Some(connection),
            quarantine: &self.quarantined,
        };
        let result = self
            .read(statement, &mut checkout, work_end, deadline)
            .await;
        if !matches!(&result, ReservedCompletion::Unconfirmed) {
            drop(checkout.connection.take());
        }
        result
    }
    async fn read(
        &self,
        statement: Query<'_, Postgres, PgArguments>,
        checkout: &mut ReservedCheckout<'_>,
        work_end: Instant,
        deadline: Instant,
    ) -> ReservedCompletion<PgRow> {
        let now = Instant::now();
        let remaining = work_end.saturating_duration_since(now);
        // Give timeout setup and delivery of a database error separate
        // margins inside the same pre-cleanup time window.
        let setup_end = now + remaining / 4;
        let statement_ms = (remaining / 2).min(self.statement_limit).as_millis();
        if statement_ms == 0 {
            return ReservedCompletion::NotDispatched;
        }
        let Some(connection) = checkout.connection.as_deref_mut() else {
            return ReservedCompletion::Unconfirmed;
        };
        let setting = format!("{statement_ms}ms");
        let armed = timeout_at(
            setup_end.into(),
            sqlx::query("SELECT set_config('statement_timeout', $1, false)")
                .bind(setting)
                .execute(&mut *connection),
        )
        .await;
        if !matches!(armed, Ok(Ok(_))) {
            return ReservedCompletion::Unconfirmed;
        }
        let outcome = if Instant::now() >= setup_end {
            Err(SessionLivenessError::unavailable(
                "reserved statement deadline",
            ))
        } else {
            match timeout_at(work_end.into(), statement.fetch_one(&mut *connection)).await {
                Ok(Ok(row)) => WriterIdentity::from_row(&row)
                    .map_err(reserved_decode_error)
                    .and_then(|identity| {
                        if self.writer == identity {
                            Ok(row)
                        } else {
                            Err(SessionLivenessError::unavailable(
                                "reserved writer identity changed",
                            ))
                        }
                    }),
                Ok(Err(sqlx::Error::Database(error))) => {
                    tracing::debug!(
                        sqlstate = error.code().as_deref().unwrap_or("unknown"),
                        "reserved session read declined by PostgreSQL"
                    );
                    Err(SessionLivenessError::unavailable(
                        "reserved session read failed",
                    ))
                }
                _ => return ReservedCompletion::Unconfirmed,
            }
        };
        let drained = timeout_at(deadline.into(), async {
            sqlx::query("RESET statement_timeout")
                .execute(&mut *connection)
                .await?;
            connection.ping().await
        })
        .await;
        if matches!(drained, Ok(Ok(()))) && Instant::now() < deadline {
            ReservedCompletion::Drained(outcome)
        } else {
            ReservedCompletion::Unconfirmed
        }
    }
}
