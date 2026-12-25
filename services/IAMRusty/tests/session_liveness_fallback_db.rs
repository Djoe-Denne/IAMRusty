//! PG15 controls and real application checks for E3 pool and terminal state.

#[allow(dead_code)]
mod common {
    include!("common.rs");

    pub fn fallback_config(
        url: &str,
        token_env: &str,
        checkpoint_env: &str,
    ) -> anyhow::Result<(AppConfig, Arc<tempfile::TempDir>)> {
        let mut config = writer_config(url, None)?;
        let keys = create_fixture_pem_files(&mut config)?;
        config.jwt.jwks_url = Some("http://127.0.0.1:1/iam/.well-known/jwks.json".into());
        config.auth.jwt.hs256_secret = None;
        config.auth.jwt.allowed_algorithms = vec!["RS256".into()];
        config.internal_service_token = super::ORDINARY_TOKEN.into();
        config.session_checkpoint_token_env = Some(checkpoint_env.into());
        config.session_fallback = Some(iam_configuration::SessionFallbackConfig {
            token_env: Some(token_env.into()),
            max_connections: 1,
            concurrency: 1,
            spacing_ms: 1,
            response_ms: 580,
            response_margin_ms: 25,
            checkout_ms: 100,
            statement_ms: 180,
            cleanup_ms: 80,
        });
        Ok((config, keys))
    }
}
#[allow(dead_code)]
mod fixtures;
#[allow(dead_code)]
#[path = "fixtures/logical_postgres.rs"]
mod logical_postgres;

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use futures::FutureExt as _;
use iam_http_server::SERVICE_PREFIX;
use iammigration::{Migrator, MigratorTrait};
use logical_postgres::LogicalPostgres;
use rustycog::http::PeerClientCertificate;
use serial_test::serial;
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::{Connection as _, PgPool, Row as _};
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::timeout;
use tower::ServiceExt;
use uuid::Uuid;

const CHECKOUT_LIMIT: Duration = Duration::from_millis(500);
const SQL_GUARD: Duration = Duration::from_secs(6);
const WITNESS_LIMIT: Duration = Duration::from_millis(1500);
const ORDINARY_TOKEN: &str = "e3-db-fixture-ordinary-workload-token";
const RESERVED_TOKEN: &str = "e3-db-fixture-reserved-workload-token";
const CHECKPOINT_TOKEN: &str = "e3-db-fixture-checkpoint-workload-token";
const WRITER_IDENTITY: &str = "SELECT pg_backend_pid() AS pid, \
    current_setting('application_name') AS lane, \
    (SELECT system_identifier::text FROM pg_control_system()) AS system_id, \
    (SELECT oid::bigint FROM pg_database WHERE datname = current_database()) AS database_oid, \
    pg_is_in_recovery() AS standby";

#[tokio::test]
#[serial]
async fn pg15_witnesses_pool_independence_and_statement_terminal_state() {
    let mut pg = LogicalPostgres::start().await.expect("start owned PG15");
    let result = AssertUnwindSafe(timeout(Duration::from_secs(90), exercise(&mut pg)))
        .catch_unwind()
        .await;
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned PG15 cleanup failed; primary must reconcile tracked IDs");
    }
    match result {
        Ok(result) => result.expect("PG15 control deadline"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
    cleanup.expect("release owned PG15 fixture");
}

async fn exercise(pg: &mut LogicalPostgres) {
    pg.initialize().await.expect("initialize owned PG15");
    let run = Uuid::new_v4().simple().to_string();
    let ordinary = named_pool(pg, &format!("e3-ordinary-{run}")).await;
    let reserved = named_pool(pg, &format!("e3-reserved-{run}")).await;
    let observer = named_pool(pg, &format!("e3-observer-{run}")).await;
    let blocker = named_pool(pg, &format!("e3-blocker-{run}")).await;

    check_other_pool_remains_live(&reserved, &ordinary, &observer).await;
    check_other_pool_remains_live(&ordinary, &reserved, &observer).await;
    check_statement_deadline(&reserved, &observer, &blocker).await;
}

async fn named_pool(pg: &LogicalPostgres, label: &str) -> PgPool {
    let options = pg
        .writer
        .as_ref()
        .expect("initialized PG15 writer")
        .get_postgres_connection_pool()
        .connect_options()
        .as_ref()
        .clone()
        .application_name(label);
    timeout(
        SQL_GUARD,
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(CHECKOUT_LIMIT)
            .connect_with(options),
    )
    .await
    .expect("fixture pool open deadline")
    .unwrap_or_else(|_| panic!("could not open owned PG15 witness pool"))
}

fn assert_same_primary(actual: &PgRow, expected: &PgRow) {
    assert!(!actual.get::<bool, _>("standby"));
    assert!(!expected.get::<bool, _>("standby"));
    assert_eq!(
        actual.get::<String, _>("system_id"),
        expected.get::<String, _>("system_id")
    );
    assert_eq!(
        actual.get::<i64, _>("database_oid"),
        expected.get::<i64, _>("database_oid")
    );
}

async fn check_other_pool_remains_live(held: &PgPool, free: &PgPool, observer: &PgPool) {
    let mut lease = held.acquire().await.expect("hold the sole checkout");
    let held_identity = timeout(
        SQL_GUARD,
        sqlx::query(WRITER_IDENTITY).fetch_one(&mut *lease),
    )
    .await
    .expect("held identity read deadline")
    .expect("read held identity");
    let observer_identity = timeout(SQL_GUARD, sqlx::query(WRITER_IDENTITY).fetch_one(observer))
        .await
        .expect("observer identity read deadline")
        .expect("read observer identity");
    assert_same_primary(&held_identity, &observer_identity);

    let refused = timeout(SQL_GUARD, held.acquire())
        .await
        .expect("pool must enforce its own checkout deadline");
    assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)));
    let free_identity = timeout(SQL_GUARD, sqlx::query(WRITER_IDENTITY).fetch_one(free))
        .await
        .expect("independent pool read deadline")
        .expect("other lane must execute SQL with the first lane still occupied");
    assert_same_primary(&free_identity, &observer_identity);
    assert_ne!(
        held_identity.get::<String, _>("lane"),
        free_identity.get::<String, _>("lane")
    );
    assert_ne!(
        held_identity.get::<i32, _>("pid"),
        free_identity.get::<i32, _>("pid")
    );
    assert_eq!(held.size(), 1);
    assert_eq!(free.size(), 1);
    drop(lease);
}

async fn check_statement_deadline(reserved: &PgPool, observer: &PgPool, blocker: &PgPool) {
    timeout(
        SQL_GUARD,
        sqlx::query("CREATE TABLE public.e3_deadline_probe (id integer)").execute(observer),
    )
    .await
    .expect("create deadline probe guard")
    .expect("create the private probe relation");
    let mut barrier = blocker.begin().await.expect("begin private lock holder");
    let blocker_pid = timeout(SQL_GUARD, async {
        sqlx::query("SET LOCAL idle_in_transaction_session_timeout = '5s'")
            .execute(&mut *barrier)
            .await?;
        sqlx::query("LOCK TABLE public.e3_deadline_probe IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *barrier)
            .await?;
        sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
            .fetch_one(&mut *barrier)
            .await
    })
    .await
    .expect("lock holder SQL deadline")
    .expect("hold lock on the probe relation");
    prove_deadline_while_locked(reserved, observer, blocker_pid).await;
    timeout(SQL_GUARD, barrier.rollback())
        .await
        .expect("release holder deadline")
        .expect("release private relation lock");

    let recovered = timeout(
        SQL_GUARD,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM public.e3_deadline_probe")
            .fetch_one(reserved),
    )
    .await
    .expect("recovery deadline")
    .expect("fresh SQL succeeds after release");
    assert_eq!(recovered, 0);
}

async fn prove_deadline_while_locked(reserved: &PgPool, observer: &PgPool, blocker_pid: i32) {
    let mut operation = reserved.acquire().await.expect("lease reserved backend");
    let target_pid = timeout(SQL_GUARD, async {
        sqlx::query("SET statement_timeout = '2s'")
            .execute(&mut *operation)
            .await?;
        sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
            .fetch_one(&mut *operation)
            .await
    })
    .await
    .expect("reserved deadline setup guard")
    .expect("set fixture session statement timeout");
    let statement = async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM public.e3_deadline_probe")
            .fetch_one(&mut *operation)
            .await
    };
    let (outcome, ()) = timeout(SQL_GUARD, async {
        tokio::join!(
            statement,
            wait_until_blocked(observer, target_pid, blocker_pid)
        )
    })
    .await
    .expect("database statement did not finish within fixture guard");
    let sqlx::Error::Database(error) = outcome.expect_err("blocked read must fail at PostgreSQL")
    else {
        panic!("expected server SQLSTATE, not driver or caller timeout");
    };
    assert_eq!(error.code().as_deref(), Some("57014"));

    // Synchronize the checked-out protocol. Independently verify the target
    // is idle and the holder has not yet released its conflicting lock.
    timeout(SQL_GUARD, operation.ping())
        .await
        .expect("protocol synchronization deadline")
        .expect("reserved connection reached protocol readiness");
    let terminal = timeout(
        SQL_GUARD,
        sqlx::query_scalar::<_, bool>(
            "SELECT state = 'idle' AND cardinality(pg_blocking_pids(pid)) = 0 \
                AND EXISTS (SELECT 1 FROM pg_locks WHERE pid = $2 AND granted \
                 AND relation = 'public.e3_deadline_probe'::regclass \
                 AND mode = 'AccessExclusiveLock') \
             FROM pg_stat_activity WHERE pid = $1",
        )
        .bind(target_pid)
        .bind(blocker_pid)
        .fetch_one(observer),
    )
    .await
    .expect("terminal observation deadline")
    .expect("observer must see the reserved backend");
    assert!(
        terminal,
        "server must be terminal while the lock remains held"
    );
}

async fn wait_until_blocked(observer: &PgPool, target_pid: i32, blocker_pid: i32) {
    timeout(WITNESS_LIMIT, async {
        loop {
            let blocked = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1 \
                 AND state = 'active' AND $2 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(target_pid)
            .bind(blocker_pid)
            .fetch_one(observer)
            .await
            .expect("observe the exact blocked PostgreSQL statement");
            if blocked {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no causal lock witness before statement timeout");
}

#[tokio::test]
#[serial]
async fn opted_in_app_isolates_pools_and_drains_a_server_statement_timeout() {
    let mut pg = LogicalPostgres::start().await.expect("start owned PG15");
    let result = AssertUnwindSafe(timeout(Duration::from_secs(90), exercise_app(&mut pg)))
        .catch_unwind()
        .await;
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned PG15 cleanup failed; primary must reconcile tracked IDs");
    }
    match result {
        Ok(result) => result.expect("PG15 application test deadline"),
        Err(panic) => std::panic::resume_unwind(panic),
    }
    cleanup.expect("release owned PG15 fixture");
}

async fn exercise_app(pg: &mut LogicalPostgres) {
    pg.initialize().await.expect("initialize owned PG15");
    let writer = pg.writer.as_ref().expect("fixture writer");
    Migrator::up(writer.as_ref(), None)
        .await
        .expect("migrate fixture IAM writer");
    let token_env = format!("IAM_E3_RESERVED_PROBE_{}", Uuid::new_v4().simple());
    let checkpoint_env = format!("IAM_E3_CHECKPOINT_PROBE_{}", Uuid::new_v4().simple());
    let (config, _keys) = common::fallback_config(&pg.writer_url(), &token_env, &checkpoint_env)
        .expect("resolve isolated IAM test configuration");
    std::env::set_var(&token_env, RESERVED_TOKEN);
    std::env::set_var(&checkpoint_env, CHECKPOINT_TOKEN);
    let result = Box::pin(iam_setup::app::build_app_with_fallback_pool_probe(
        config,
        common::mock_publisher(Arc::new(rustycog::testing::MockEventPublisher::new())),
        readiness::ComponentStatus::Injected,
    ))
    .await;
    std::env::remove_var(&token_env);
    std::env::remove_var(&checkpoint_env);
    let (app, pools) = result.expect("build real opted-in IAM app");
    let (ordinary, reserved) = pools.expect("composition supplied distinct writer handles");
    let routes = Router::new().nest(SERVICE_PREFIX, app.router());
    let request = ApplicationProbe { routes };
    request.assert_lookup_completes().await;

    let observer = named_pool(pg, "e3-app-observer").await;
    let blocker = named_pool(pg, "e3-app-blocker").await;
    let ordinary_identity = sqlx::query(WRITER_IDENTITY)
        .fetch_one(&ordinary)
        .await
        .unwrap();
    let reserved_identity = sqlx::query(WRITER_IDENTITY)
        .fetch_one(&reserved)
        .await
        .unwrap();
    let witness_identity = sqlx::query(WRITER_IDENTITY)
        .fetch_one(&observer)
        .await
        .unwrap();
    assert_same_primary(&ordinary_identity, &witness_identity);
    assert_same_primary(&reserved_identity, &witness_identity);
    assert_ne!(
        ordinary_identity.get::<i32, _>("pid"),
        reserved_identity.get::<i32, _>("pid")
    );
    assert_eq!(
        reserved_identity.get::<String, _>("lane"),
        "iam-session-fallback"
    );
    assert_eq!(reserved.options().get_max_connections(), 1);

    let held_reserved = reserved.acquire().await.expect("hold reserved checkout");
    request.assert_checkpoint_commits().await;
    assert_eq!(request.lookup().await, StatusCode::SERVICE_UNAVAILABLE);
    drop(held_reserved);
    request.assert_lookup_completes().await;

    let mut held_ordinary = Vec::new();
    for _ in 0..ordinary.options().get_max_connections() {
        held_ordinary.push(
            ordinary
                .acquire()
                .await
                .expect("exhaust ordinary checkouts"),
        );
    }
    assert!(ordinary.try_acquire().is_none());
    request.assert_lookup_completes().await;
    drop(held_ordinary);

    assert_app_statement_deadline(&request, &reserved, &observer, &blocker).await;
}

struct ApplicationProbe {
    routes: Router,
}

impl ApplicationProbe {
    async fn lookup(&self) -> StatusCode {
        // Capacity and database probes must not hit the 1 ms pacing limit.
        tokio::time::sleep(Duration::from_millis(2)).await;
        let body = serde_json::json!({"digest": "ab".repeat(32)});
        let mut request = Request::post("/iam/internal/auth/browser-session/fallback")
            .header("content-type", "application/json")
            .header("x-iam-session-fallback-token", RESERVED_TOKEN)
            .body(Body::from(body.to_string()))
            .unwrap();
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: Vec::new() });
        self.send(request).await
    }

    async fn send(&self, request: Request<Body>) -> StatusCode {
        timeout(SQL_GUARD, self.routes.clone().oneshot(request))
            .await
            .expect("application response guard")
            .unwrap()
            .status()
    }

    async fn assert_lookup_completes(&self) {
        // No session has this digest. A completed lookup returns 404; an
        // unavailable reserved writer returns 503.
        assert_eq!(self.lookup().await, StatusCode::NOT_FOUND);
    }

    async fn assert_checkpoint_commits(&self) {
        let body = serde_json::json!({"challenge": Uuid::new_v4()});
        let request = Request::post("/iam/internal/auth/session-liveness/checkpoint")
            .header("content-type", "application/json")
            .header("x-iam-checkpoint-token", CHECKPOINT_TOKEN)
            .body(Body::from(body.to_string()))
            .unwrap();
        assert_eq!(self.send(request).await, StatusCode::NO_CONTENT);
    }
}

#[derive(Clone, Default)]
struct DeadlineTrace(Arc<Mutex<Vec<u8>>>);

impl DeadlineTrace {
    fn saw_statement_timeout(&self) -> bool {
        let output = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        String::from_utf8_lossy(&output).lines().any(|line| {
            line.contains("reserved session read declined by PostgreSQL")
                && line
                    .split_ascii_whitespace()
                    .any(|field| matches!(field, "sqlstate=\"57014\"" | "sqlstate=57014"))
        })
    }
}

impl std::io::Write for DeadlineTrace {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn assert_app_statement_deadline(
    request: &ApplicationProbe,
    reserved: &PgPool,
    observer: &PgPool,
    blocker: &PgPool,
) {
    let trace = DeadlineTrace::default();
    let writer = trace.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut barrier = blocker
        .begin()
        .await
        .expect("start separate deadline barrier");
    sqlx::query("SET LOCAL idle_in_transaction_session_timeout = '5s'")
        .execute(&mut *barrier)
        .await
        .unwrap();
    sqlx::query("LOCK TABLE public.iam_browser_session_admission IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *barrier)
        .await
        .unwrap();
    let blocking_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
    let target_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(reserved)
        .await
        .unwrap();
    let (response, ()) = tokio::join!(
        request.lookup(),
        wait_until_blocked(observer, target_pid, blocking_pid)
    );
    assert_eq!(response, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        trace.saw_statement_timeout(),
        "adapter must receive PostgreSQL's statement-timeout error"
    );
    let idle: bool = sqlx::query_scalar(
        "SELECT state = 'idle' AND EXISTS (SELECT 1 FROM pg_locks WHERE pid = $2 AND granted \
         AND relation = 'public.iam_browser_session_admission'::regclass AND mode = 'AccessExclusiveLock') \
         FROM pg_stat_activity WHERE pid = $1",
    )
    .bind(target_pid)
    .bind(blocking_pid)
    .fetch_one(observer)
    .await
    .unwrap();
    assert!(
        idle,
        "reserved query must be terminal with holder still active"
    );
    barrier
        .rollback()
        .await
        .expect("release fixture deadline barrier");
    request.assert_lookup_completes().await;
}
