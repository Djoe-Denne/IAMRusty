use crate::{common, fixtures::DbFixtures};
use futures::FutureExt as _;
use iam_domain::port::session_fallback::{ReservedCompletion, ReservedSessionChecker as _};
use iam_infra::repository::session_liveness::PostgresReservedSessionChecker;
use reqwest::StatusCode;
use rustycog::http::SessionLivenessError;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::{
    panic::AssertUnwindSafe,
    time::{Duration, Instant},
};

#[path = "../fixtures/logical_postgres.rs"]
mod logical_postgres;
use logical_postgres::{epoch, scalar_bool, wait_epoch, LogicalPostgres};
#[path = "browser_established_lifecycle.rs"]
mod established_lifecycle;
#[path = "browser_link_writer.rs"]
mod link_writer;
#[path = "password_recovery_replica_qualification.rs"]
mod qualification;
#[path = "browser_replay_ledger.rs"]
mod replay_ledger;
#[path = "password_recovery_projection_upgrade.rs"]
mod upgrade;

const BROWSER_ISSUER: &str = "https://logical-recovery.example.invalid/iam";
const BROWSER_HASH: &str = "abababababababababababababababababababababababababababababababab";
const ENDED_HASH: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

#[tokio::test]
#[serial]
async fn recovery_commit_reaches_real_pg15_subscriber() {
    let mut pg = LogicalPostgres::start()
        .await
        .expect("start owned logical PG15");
    let outcome = AssertUnwindSafe(tokio::time::timeout(
        Duration::from_secs(180),
        exercise_contract(&mut pg),
    ))
    .catch_unwind()
    .await;
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned logical PG15 cleanup failed; primary must reconcile tracked IDs");
    }
    match outcome {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(result) => {
            result.expect("logical-replication scenario exceeded its 180-second deadline");
        }
    }
    cleanup.expect("join owned IAM listeners and stop/remove tracked PG15");
}

async fn exercise_contract(pg: &mut LogicalPostgres) {
    const CHECKPOINT_TOKEN_ENV: &str = "IAM_LOGICAL_REPLICA_FIXTURE_CHECKPOINT_TOKEN";
    pg.initialize()
        .await
        .expect("initialize isolated PG15 databases");
    pg.prove_transport()
        .await
        .expect("prove control replication before product assertions");
    let writer = pg.writer.as_ref().expect("initialized writer");
    let advanced = upgrade::verify_upgrade_and_downgrade(writer).await;
    let checkpoint_token = uuid::Uuid::new_v4().simple().to_string();
    std::env::set_var(CHECKPOINT_TOKEN_ENV, &checkpoint_token);
    let result = Box::pin(common::setup_test_server_on_writer(
        writer.clone(),
        &pg.writer_url(),
        CHECKPOINT_TOKEN_ENV,
    ))
    .await;
    std::env::remove_var(CHECKPOINT_TOKEN_ENV);
    let (base, _) = result.expect("start real IAM on owned logical writer");
    let user = DbFixtures::create_user_with_email_password(
        writer,
        "logical-recovery@example.com",
        "OldLogical1!",
        Some("logical_recovery"),
    )
    .await
    .expect("seed account through existing fixture");
    assert_eq!(user.model().auth_epoch, "0");
    let browser_fallback = prepare_browser_fallback(writer, user.id()).await;
    assert_terminated_lookup(writer, &browser_fallback, user.id()).await;
    let proof = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(writer.clone())
        .await
        .expect("seed recovery proof");
    let source_exists = scalar_bool(
        writer,
        "SELECT to_regclass('public.iam_session_liveness_epochs') IS NOT NULL AS ok",
    )
    .await
    .expect("inspect production source without undefined-table failure");
    if source_exists {
        verify_initial_projection(
            pg,
            writer,
            advanced.expect("registered upgrade seeded an advanced account"),
            user.id(),
        )
        .await;
    }

    confirm_and_check_writer(writer, &base, proof.token(), user.id()).await;
    assert_reset_refuses_admission_but_preserves_logout_binding(&browser_fallback, user.id()).await;
    // Do not return/skip when the source is absent: reach this exact
    // behavioral assertion AFTER the independent transport and HTTP controls.
    let projected = if source_exists {
        epoch(writer, user.id())
            .await
            .expect("read production source epoch")
    } else {
        None
    };
    assert_eq!(
        projected.as_deref(),
        Some("1"),
        "ADR 0317: transport is proven and users.auth_epoch=1, but the production source \
             projection is absent or stale; subscriber delivery cannot be established"
    );
    let subscriber = pg.subscriber.as_ref().expect("subscriber");
    assert!(
        wait_epoch(subscriber, user.id())
            .await
            .expect("observe ordinary apply"),
        "committed reset did not advance the real subscriber to epoch 1 within 20 seconds"
    );
    assert_eq!(
        epoch(subscriber, user.id())
            .await
            .expect("read applied epoch")
            .as_deref(),
        Some("1"),
        "the production epoch must reach the real PG15 subscriber"
    );
    qualification::rollback_pause_resume(pg, &base, user.id(), &checkpoint_token).await;
    upgrade::verify_deleted_account(pg, advanced.expect("backfilled advanced account")).await;
}

async fn assert_reset_refuses_admission_but_preserves_logout_binding(
    checker: &PostgresReservedSessionChecker,
    user: uuid::Uuid,
) {
    let lookup = |logout| {
        checker.lookup_browser_reserved(
            BROWSER_ISSUER,
            BROWSER_HASH,
            logout,
            Instant::now() + Duration::from_secs(2),
        )
    };
    assert!(matches!(
        lookup(false).await,
        ReservedCompletion::Drained(Err(SessionLivenessError::Revoked))
    ));
    let ReservedCompletion::Drained(Ok(binding)) = lookup(true).await else {
        panic!("logout can still prove possession for its own ended session");
    };
    assert_eq!(binding.user_id, user);
    assert_eq!(binding.auth_epoch, 0);
}

async fn assert_terminated_lookup(
    writer: &sea_orm::DatabaseConnection,
    checker: &PostgresReservedSessionChecker,
    user: uuid::Uuid,
) {
    writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO public.iam_browser_states (
               reference_hash, issuer, kind, public_jwk, user_id, auth_epoch, terminated,
               created_at, expires_at, idle_expires_at
             ) VALUES ($1, $2, 'session', '{}', $3, '0', TRUE, statement_timestamp(),
                       statement_timestamp()+INTERVAL '1 hour', statement_timestamp()+INTERVAL '30 minutes')",
            [ENDED_HASH.into(), BROWSER_ISSUER.into(), user.into()],
        ))
        .await
        .expect("seed terminated session at the current epoch");
    let lookup = |logout| {
        checker.lookup_browser_reserved(
            BROWSER_ISSUER,
            ENDED_HASH,
            logout,
            Instant::now() + Duration::from_secs(2),
        )
    };
    assert!(matches!(
        lookup(false).await,
        ReservedCompletion::Drained(Err(SessionLivenessError::Revoked))
    ));
    assert!(
        matches!(lookup(true).await, ReservedCompletion::Drained(Ok(binding)) if binding.user_id == user)
    );
    writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE public.iam_browser_states
             SET created_at=statement_timestamp()-INTERVAL '2 hours',
                 expires_at=statement_timestamp()-INTERVAL '1 hour'
             WHERE reference_hash=$1",
            [ENDED_HASH.into()],
        ))
        .await
        .expect("put the terminated fixture beyond its absolute deadline");
    assert!(matches!(
        lookup(true).await,
        ReservedCompletion::Drained(Err(SessionLivenessError::Revoked))
    ));
}

async fn prepare_browser_fallback(
    writer: &sea_orm::DatabaseConnection,
    user: uuid::Uuid,
) -> PostgresReservedSessionChecker {
    writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO public.iam_browser_states (
                reference_hash, issuer, kind, public_jwk, user_id, auth_epoch,
                created_at, expires_at, idle_expires_at
            ) VALUES ($1, $2, 'session', '{}', $3, '0', clock_timestamp(),
                      clock_timestamp() + INTERVAL '1 hour', clock_timestamp() + INTERVAL '30 minutes')",
            [BROWSER_HASH.into(), BROWSER_ISSUER.into(), user.into()],
        ))
        .await
        .expect("insert fixture established session on ordinary writer");
    let ordinary = writer.get_postgres_connection_pool();
    let reserved = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy_with(ordinary.connect_options().as_ref().clone());
    let checker = PostgresReservedSessionChecker::new(
        ordinary,
        reserved,
        Duration::from_millis(300),
        Duration::from_millis(300),
        Duration::from_secs(3),
    )
    .await
    .expect("verify writer identity on both pools");
    let outcome = checker
        .lookup_browser_reserved(
            BROWSER_ISSUER,
            BROWSER_HASH,
            false,
            Instant::now() + Duration::from_secs(2),
        )
        .await;
    let ReservedCompletion::Drained(Ok(view)) = outcome else {
        panic!("live established session must be returned by the reserved primary lane");
    };
    assert_eq!(view.user_id, user);
    assert_eq!(view.auth_epoch, 0);
    checker
}

async fn verify_initial_projection(
    pg: &LogicalPostgres,
    writer: &sea_orm::DatabaseConnection,
    advanced: uuid::Uuid,
    recovery_subject: uuid::Uuid,
) {
    assert!(
        scalar_bool(
            writer,
            "SELECT to_regclass('public.iam_session_liveness_checkpoints') IS NOT NULL AS ok"
        )
        .await
        .expect("inspect checkpoint source"),
        "ADR 0317 requires the checkpoint relation in the same publication"
    );
    pg.subscribe_projection()
        .await
        .expect("initialize trusted production subscription");
    let subscriber = pg.subscriber.as_ref().expect("subscriber");
    assert_eq!(
        epoch(subscriber, advanced)
            .await
            .expect("read migrated subscriber account")
            .as_deref(),
        Some("43")
    );
    upgrade::verify_admission_grants(pg, advanced).await;
    assert_eq!(
        epoch(subscriber, recovery_subject)
            .await
            .expect("read bootstrap epoch")
            .as_deref(),
        Some("0"),
        "ordinary initial synchronization must include the existing epoch-zero account"
    );
    verify_browser_session_applies(pg, recovery_subject).await;
}

async fn verify_browser_session_applies(pg: &LogicalPostgres, subject: uuid::Uuid) {
    let writer = pg.writer.as_ref().expect("writer");
    let subscriber = pg.subscriber.as_ref().expect("subscriber");
    // This seeded row witnesses publication and apply, not cryptographic admission.
    let reference = format!("{:064x}", subject.as_u128());
    writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO public.iam_browser_states
                 (reference_hash, issuer, kind, public_jwk, user_id, auth_epoch,
                  created_at, expires_at, idle_expires_at)
             VALUES ($1, $2, 'session', '{}', $3, '0',
                      now(), now() + interval '12 hours', now() + interval '30 minutes')",
            [
                reference.clone().into(),
                BROWSER_ISSUER.into(),
                subject.into(),
            ],
        ))
        .await
        .expect("seed browser projection source");
    let checkpoint = pg
        .publish_checkpoint()
        .await
        .expect("checkpoint after session");
    assert!(
        pg.wait_checkpoint_epoch(checkpoint, subject, 0)
            .await
            .expect("subscriber checkpoint"),
        "the checkpoint written after the session must reach the subscriber"
    );
    let pool = subscriber.get_postgres_connection_pool();
    let (configured_generation, ready_generation): (uuid::Uuid, uuid::Uuid) = sqlx::query_as(
        "SELECT configured_generation, generation FROM public.iam_session_liveness_ready",
    )
    .fetch_one(pool)
    .await
    .expect("load the operator and active subscription generations");
    let snapshot = subscriber
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            include_str!("../../../../workers/ext-authz/src/browser_snapshot.sql"),
            [
                configured_generation.into(),
                checkpoint.into(),
                reference.into(),
            ],
        ))
        .await
        .expect("execute the worker's production snapshot query")
        .expect("snapshot for the current operator generation");
    assert_eq!(
        snapshot.try_get::<uuid::Uuid>("", "generation").unwrap(),
        ready_generation
    );
    assert!(snapshot.try_get::<bool>("", "applied").unwrap());
    assert_eq!(
        snapshot.try_get::<uuid::Uuid>("", "user_id").unwrap(),
        subject
    );
    for column in ["account_epoch", "session_epoch"] {
        assert_eq!(snapshot.try_get::<String>("", column).unwrap(), "0");
    }
    assert_eq!(
        snapshot.try_get::<String>("", "issuer").unwrap(),
        BROWSER_ISSUER
    );
    assert_eq!(snapshot.try_get::<String>("", "public_jwk").unwrap(), "{}");
    assert!(!snapshot.try_get::<bool>("", "terminated").unwrap());
    let expiry: chrono::DateTime<chrono::Utc> = snapshot.try_get("", "expires_at").unwrap();
    let idle: chrono::DateTime<chrono::Utc> = snapshot.try_get("", "idle_expires_at").unwrap();
    assert!(chrono::Utc::now() < idle && idle < expiry);
}

async fn confirm_and_check_writer(
    writer: &sea_orm::DatabaseConnection,
    base: &str,
    token: &str,
    subject: uuid::Uuid,
) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("build bounded HTTP client");
    let confirmation = client
        .post(format!("{base}/api/auth/password/reset-confirm"))
        .json(&json!({"token": token, "new_password": "NewLogical2!"}))
        .send()
        .await
        .expect("confirm recovery through real IAM HTTP");
    assert_eq!(confirmation.status(), StatusCode::OK);
    assert_eq!(
        confirmation
            .json::<Value>()
            .await
            .expect("read confirmation"),
        json!({"message": "Password has been successfully reset"}),
        "recovery must succeed without issuing a session"
    );
    let account = writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT auth_epoch FROM public.users WHERE id=$1",
            [subject.into()],
        ))
        .await
        .expect("read committed account")
        .expect("account exists");
    assert_eq!(
        account
            .try_get::<String>("", "auth_epoch")
            .expect("read account epoch"),
        "1",
        "successful HTTP recovery must commit the writer epoch"
    );
}
