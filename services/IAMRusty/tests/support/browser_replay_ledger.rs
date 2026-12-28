//! Shared replay SQL contract on the owned subscriber DB, not worker/mesh proof.
use super::logical_postgres::{scalar_bool, LogicalPostgres};
use browser_session_proof::{
    challenge::{ChallengeKey, SessionBinding, VerifiedChallenge},
    replay::ReplayLedger,
};
use futures::FutureExt as _;
use sea_orm::{ConnectionTrait as _, DatabaseConnection};
use sqlx::{postgres::PgQueryResult, Connection as _, PgConnection};
use std::{io::ErrorKind, panic::AssertUnwindSafe, path::Path, time::Duration};

const SESSION: [u8; 32] = [0x11; 32];
const NONCE: [u8; 32] = [0x22; 32];
const OTHER_SESSION: [u8; 32] = [0x33; 32];
const OTHER_NONCE: [u8; 32] = [0x44; 32];
const CONSUME: &str = "SELECT iam_browser_replay.consume(\
    $1::bytea, $2::bytea, clock_timestamp() + $3::text::interval)";

#[tokio::test]
#[serial_test::serial]
async fn shared_replay_ledger_commits_one_winner_and_restricts_runtime_roles() {
    let mut pg = LogicalPostgres::start_with_tls()
        .await
        .unwrap_or_else(|_| panic!("owned replay PostgreSQL startup failed"));
    let outcome = AssertUnwindSafe(tokio::time::timeout(
        Duration::from_secs(90),
        exercise(&mut pg),
    ))
    .catch_unwind()
    .await;
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned replay PostgreSQL cleanup failed; parent must reconcile tracked IDs");
    }
    match outcome {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(result) => assert!(
            result.is_ok(),
            "shared replay witness exceeded its deadline"
        ),
    }
    assert!(
        cleanup.is_ok(),
        "owned replay PostgreSQL cleanup must succeed"
    );
}

pub(super) async fn install_if_present(owner: &DatabaseConnection) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ops/deploy/iam-session-replica/replay.sql");
    let sql = match std::fs::read_to_string(path) {
        Ok(sql) => Some(sql),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!(
            "replay deployment SQL fixture read failed: {:?}",
            error.kind()
        ),
    };
    if let Some(sql) = sql {
        owner
            .execute_unprepared(&sql)
            .await
            .unwrap_or_else(|_| panic!("trusted owner replay SQL installation failed"));
    }
    // Missing baseline SQL is not a skip or a compile-time include failure.
    let exists = scalar_bool(
        owner,
        "SELECT CASE WHEN to_regnamespace('iam_browser_replay') IS NULL THEN FALSE \
         ELSE to_regprocedure('iam_browser_replay.consume(bytea,bytea,timestamptz)') \
         IS NOT NULL END AS ok",
    )
    .await
    .unwrap_or_else(|_| panic!("replay function catalog inspection failed"));
    assert!(
        exists,
        "shared replay consume(bytea,bytea,timestamptz) must exist after successful PostgreSQL bootstrap"
    );
}

pub(super) async fn provision_roles(owner: &DatabaseConnection) -> (String, String) {
    let replay_password = uuid::Uuid::new_v4().simple().to_string();
    let admission_password = uuid::Uuid::new_v4().simple().to_string();
    // These are fresh logins in the disposable cluster, never external credentials.
    let sql = format!(
        "CREATE ROLE iam_session_replay LOGIN PASSWORD '{replay_password}'; \
         CREATE ROLE iam_session_admission LOGIN PASSWORD '{admission_password}';"
    );
    owner
        .execute_unprepared(&sql)
        .await
        .unwrap_or_else(|_| panic!("replay fixture role provisioning failed"));
    (replay_password, admission_password)
}

async fn connect_role(owner: &DatabaseConnection, role: &str, password: &str) -> PgConnection {
    let options = owner
        .get_postgres_connection_pool()
        .connect_options()
        .as_ref()
        .clone()
        .username(role)
        .password(password);
    let mut connection = PgConnection::connect_with(&options)
        .await
        .unwrap_or_else(|_| panic!("replay fixture role connection failed"));
    sqlx::query("SET statement_timeout = '5s'")
        .execute(&mut connection)
        .await
        .unwrap_or_else(|_| panic!("replay fixture statement deadline setup failed"));
    connection
}

async fn consume(
    connection: &mut PgConnection,
    session: Option<&[u8]>,
    nonce: Option<&[u8]>,
    deadline: Option<&str>,
) -> bool {
    let mut tx = connection
        .begin()
        .await
        .unwrap_or_else(|_| panic!("replay consumption transaction failed"));
    let accepted: bool = sqlx::query_scalar(CONSUME)
        .bind(session)
        .bind(nonce)
        .bind(deadline)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or_else(|_| panic!("replay consumption statement failed"));
    tx.commit()
        .await
        .unwrap_or_else(|_| panic!("replay consumption commit failed"));
    accepted
}

async fn invalid_inputs(connection: &mut PgConnection) {
    let short = [0x55; 31];
    let long = [0x66; 33];
    for (session, nonce, deadline) in [
        (None, Some(OTHER_NONCE.as_slice()), Some("30 seconds")),
        (Some(OTHER_SESSION.as_slice()), None, Some("30 seconds")),
        (
            Some(short.as_slice()),
            Some(OTHER_NONCE.as_slice()),
            Some("30 seconds"),
        ),
        (
            Some(long.as_slice()),
            Some(OTHER_NONCE.as_slice()),
            Some("30 seconds"),
        ),
        (
            Some(OTHER_SESSION.as_slice()),
            Some(short.as_slice()),
            Some("30 seconds"),
        ),
        (
            Some(OTHER_SESSION.as_slice()),
            Some(long.as_slice()),
            Some("30 seconds"),
        ),
        (
            Some(OTHER_SESSION.as_slice()),
            Some(OTHER_NONCE.as_slice()),
            None,
        ),
        (
            Some(OTHER_SESSION.as_slice()),
            Some(OTHER_NONCE.as_slice()),
            Some("-1 second"),
        ),
        (
            Some(OTHER_SESSION.as_slice()),
            Some(OTHER_NONCE.as_slice()),
            Some("120 seconds"),
        ),
    ] {
        assert!(
            !consume(connection, session, nonce, deadline).await,
            "malformed digests and invalid challenge deadlines must return false"
        );
    }
    assert!(
        consume(
            connection,
            Some(&OTHER_SESSION),
            Some(&OTHER_NONCE),
            Some("30 seconds")
        )
        .await,
        "invalid attempts must not consume a later valid digest pair"
    );
}

fn assert_denied(result: Result<PgQueryResult, sqlx::Error>) {
    let denied = match result {
        Err(error) => error
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::code)
            .is_some_and(|code| code == "42501"),
        Ok(_) => false,
    };
    assert!(
        denied,
        "restricted replay operation must fail with insufficient_privilege"
    );
}

async fn denied_operations(replay: &mut PgConnection, admission: &mut PgConnection) {
    for sql in [
        "SELECT 1 FROM iam_browser_replay.consumed LIMIT 1",
        "DELETE FROM iam_browser_replay.consumed",
    ] {
        assert_denied(sqlx::query(sql).execute(&mut *replay).await);
    }
    assert_denied(
        sqlx::query(CONSUME)
            .bind(SESSION.as_slice())
            .bind(NONCE.as_slice())
            .bind("30 seconds")
            .execute(&mut *admission)
            .await,
    );
}

async fn exercise(pg: &mut LogicalPostgres) {
    pg.initialize()
        .await
        .unwrap_or_else(|_| panic!("isolated replay PostgreSQL bootstrap failed"));
    let owner = pg
        .subscriber
        .as_ref()
        .unwrap_or_else(|| panic!("bootstrapped replay subscriber is missing"));
    let (replay_password, admission_password) = provision_roles(owner).await;
    install_if_present(owner).await;
    let mut first = connect_role(owner, "iam_session_replay", &replay_password).await;
    let mut second = connect_role(owner, "iam_session_replay", &replay_password).await;
    let mut admission = connect_role(owner, "iam_session_admission", &admission_password).await;
    let separated = scalar_bool(
        owner,
        "SELECT NOT has_schema_privilege('iam_session_admission','iam_browser_replay','USAGE') \
         AND NOT has_function_privilege('iam_session_admission', \
         'iam_browser_replay.consume(bytea,bytea,timestamptz)','EXECUTE') AS ok",
    )
    .await
    .unwrap_or_else(|_| panic!("replay privilege inspection failed"));
    assert!(
        separated,
        "subscriber role must lack replay schema usage and consume execution"
    );
    let identities: (i32, i32) = (
        sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut first)
            .await
            .unwrap_or_else(|_| panic!("first replay connection control failed")),
        sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut second)
            .await
            .unwrap_or_else(|_| panic!("second replay connection control failed")),
    );
    assert!(
        identities.0 != identities.1,
        "race must use independent PostgreSQL backends"
    );
    let (left, right) = tokio::join!(
        consume(&mut first, Some(&SESSION), Some(&NONCE), Some("30 seconds")),
        consume(
            &mut second,
            Some(&SESSION),
            Some(&NONCE),
            Some("30 seconds")
        ),
    );
    assert!(
        left != right,
        "exactly one concurrent valid consumption must commit true"
    );
    assert!(
        !consume(&mut first, Some(&SESSION), Some(&NONCE), Some("30 seconds")).await,
        "duplicate consumption must return false after both transactions commit"
    );
    invalid_inputs(&mut first).await;
    denied_operations(&mut first, &mut admission).await;
    verify_guarded_retention(owner).await;
    verify_runtime_ledger(pg, &replay_password).await;
    super::established_lifecycle::exercise(pg, &replay_password).await;
}

async fn verify_runtime_ledger(pg: &LogicalPostgres, password: &str) {
    let dsn = pg.replay_dsn(password).expect("fixture replay TLS DSN");
    let first = ReplayLedger::from_dsn_with_max_connections(&dsn, 4)
        .expect("first runtime replay configuration");
    let second = ReplayLedger::from_dsn_with_max_connections(&dsn, 4)
        .expect("second runtime replay configuration");
    let key = ChallengeKey::new([44; 32], [45; 16]);
    let digest = [46; 32];
    let binding = SessionBinding {
        session_digest: &digest,
        auth_epoch: 7,
        key_thumbprint: &[47; 32],
        operation: "account",
        method: "GET",
        uri: "https://iam.example.invalid/iam/api/browser/account",
    };
    let now = chrono::Utc::now() - chrono::TimeDelta::seconds(1);
    let nonce = key.issue(&binding, now).expect("fixture challenge");
    let challenge = key
        .verify(&binding, &nonce, chrono::Utc::now())
        .expect("fixture envelope");
    assert!(first
        .consume(&digest, &challenge)
        .await
        .expect("verified TLS replay write"));
    assert!(!second
        .consume(&digest, &challenge)
        .await
        .expect("independent verified TLS replay duplicate"));
    verify_interrupted_checkouts(pg, &first).await;
}

async fn verify_interrupted_checkouts(pg: &LogicalPostgres, ledger: &ReplayLedger) {
    let owner = pg.subscriber.as_ref().expect("subscriber owner");
    let pool = owner.get_postgres_connection_pool();
    let mut holder = PgConnection::connect_with(&pool.connect_options())
        .await
        .expect("independent connection to hold the replay relation");
    let mut lock = holder.begin().await.expect("replay lock transaction");
    sqlx::query("LOCK TABLE iam_browser_replay.consumed IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .expect("hold replay relation lock");
    let key = ChallengeKey::new([81; 32], [82; 16]);
    let digest = [83; 32];
    let binding = SessionBinding {
        session_digest: &digest,
        auth_epoch: 0,
        key_thumbprint: &[84; 32],
        operation: "account",
        method: "GET",
        uri: "https://iam.example.invalid/iam/api/browser/account",
    };
    let nonce = key.issue(&binding, chrono::Utc::now()).expect("challenge");
    let challenge = key
        .verify(&binding, &nonce, chrono::Utc::now())
        .expect("verified challenge");
    // The first refusal exercises the server deadline. Five caller cancellations
    // exceed the four pool slots unless interrupted checkout leases are released.
    for cancel in [false, true, true, true, true, true] {
        interrupt_checkout(pool, ledger, &digest, &challenge, cancel).await;
    }
    lock.rollback().await.expect("release replay relation");
    assert!(
        ledger
            .consume(&digest, &challenge)
            .await
            .expect("recovered replay"),
        "interrupted transactions must not commit a consumption"
    );
    assert!(!ledger
        .consume(&digest, &challenge)
        .await
        .expect("duplicate"));
}

async fn interrupt_checkout(
    owner: &sqlx::PgPool,
    ledger: &ReplayLedger,
    digest: &[u8; 32],
    challenge: &VerifiedChallenge,
    cancel: bool,
) {
    let mut consumption = Box::pin(ledger.consume(digest, challenge));
    let waiter = tokio::time::timeout(Duration::from_millis(190), async {
        loop {
            let pid: Option<i32> = sqlx::query_scalar(
                "SELECT a.pid FROM pg_stat_activity a \
                 JOIN pg_locks l ON l.pid = a.pid \
                 WHERE a.usename = 'iam_session_replay' AND NOT l.granted \
                 AND l.relation = 'iam_browser_replay.consumed'::regclass LIMIT 1",
            )
            .fetch_optional(owner)
            .await
            .expect("inspect replay waiter");
            if let Some(pid) = pid {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    let pid = tokio::select! {
        result = &mut consumption => panic!("replay finished before blocked witness: {result:?}"),
        pid = waiter => pid.expect("production adapter must reach held replay relation"),
    };
    if cancel {
        // Model a shorter outer Check/lifecycle deadline, after dispatch to PG.
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut consumption)
                .await
                .is_err()
        );
    } else {
        assert!(
            tokio::time::timeout(Duration::from_millis(180), &mut consumption)
                .await
                .expect("lock contention must resolve within the replay response budget")
                .is_err(),
            "locked replay must refuse"
        );
    }
    drop(consumption);
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1)")
                    .bind(pid)
                    .fetch_one(owner)
                    .await
                    .expect("inspect interrupted backend disposal");
            if !exists {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("interrupted backend must terminate while the relation stays locked");
}

async fn verify_guarded_retention(owner: &DatabaseConnection) {
    owner
        .execute_unprepared(
            "INSERT INTO iam_browser_replay.consumed (session_digest, nonce_digest, expires_at)
             VALUES (decode(repeat('55', 32), 'hex'), decode(repeat('66', 32), 'hex'),
                     clock_timestamp() - INTERVAL '2 minutes'),
                    (decode(repeat('55', 32), 'hex'), decode(repeat('77', 32), 'hex'),
                     clock_timestamp() - INTERVAL '20 seconds')",
        )
        .await
        .expect("seed expired replay fixture rows");
    let rows = owner
        .execute_unprepared(include_str!(
            "../../../../ops/deploy/iam-session-replica/replay-expire.sql"
        ))
        .await
        .expect("trusted owner runs replay maintenance");
    assert_eq!(rows.rows_affected(), 1);
    let retained = scalar_bool(
        owner,
        "SELECT EXISTS (SELECT 1 FROM iam_browser_replay.consumed
                         WHERE nonce_digest = decode(repeat('77', 32), 'hex'))
            AND EXISTS (SELECT 1 FROM iam_browser_replay.consumed
                         WHERE nonce_digest = decode(repeat('22', 32), 'hex')) AS ok",
    )
    .await
    .expect("verify recent and active replay entries survive");
    assert!(retained);
}
