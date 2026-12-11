//! STORY-003.01: one durable reset intent per normalized address per minute.
//! Contract: docs/contracts/iam-password-reset-email-cooldown.md
//!
//! Real HTTP and writer state qualify issuance; the injected publisher only witnesses
//! broker-publication attempts, not SMTP sends. See Telegraph's separate delivery probe.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "support/owned_task.rs"]
mod owned_task;
mod utils;

use browser_session_client::BrowserSession;
use common::{
    setup_test_replica, setup_test_server, setup_test_server_with_mock_events,
    setup_test_server_with_rate_limits,
};
use fixtures::DbFixtures;
use iam_configuration::security::AuthRateLimitConfig;
use iam_domain::port::ResetDeliveryAuthority;
use iam_events::reset_delivery::ResetDeliveryOutcome;
use iam_infra::reset_delivery::PostgresResetDeliveryAuthority;
use reqwest::{Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Barrier;
use uuid::Uuid;

const PASSWORD: &str = "CooldownTest1a!";

type Target = (Client, String, String);
type Reply = (StatusCode, String);

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}

fn address(prefix: &str) -> String {
    format!("{}@example.com", unique(prefix))
}

async fn request(client: &Client, base: &str, address: &str) -> Reply {
    let response = client
        .post(format!("{base}/api/auth/password/reset-request"))
        .timeout(Duration::from_secs(5))
        .json(&json!({ "email": address }))
        .send()
        .await
        .expect("reset-request transport");
    let status = response.status();
    (status, response.text().await.expect("reset-request body"))
}

/// Release every request at one barrier; none is detached when an assertion unwinds.
async fn race(targets: &[Target]) -> Vec<Reply> {
    let barrier = Arc::new(Barrier::new(targets.len()));
    let mut tasks = Vec::new();
    for (client, base, address) in targets {
        let client = client.clone();
        let base = base.clone();
        let address = address.clone();
        let barrier = barrier.clone();
        tasks.push(owned_task::spawn(async move {
            barrier.wait().await;
            request(&client, &base, &address).await
        }));
    }
    let mut replies = Vec::new();
    for task in tasks {
        replies.push(task.await.expect("racing reset-request task"));
    }
    replies
}

fn same_source(client: &Client, base: &str, address: &str, times: usize) -> Vec<Target> {
    (0..times)
        .map(|_| (client.clone(), base.to_owned(), address.to_owned()))
        .collect()
}

fn assert_one_acknowledgement(replies: &[Reply], reference: &str) {
    let expected = json!({
        "message": "If an account with that email exists, a password reset link has been sent."
    });
    assert!(
        serde_json::from_str::<Value>(reference).is_ok_and(|body| body == expected),
        "the reference must be the existing generic reset acknowledgement"
    );
    for (status, body) in replies {
        assert_eq!(*status, StatusCode::OK, "every reset request answers 200");
        assert!(
            body == reference,
            "admitted, suppressed, ineligible and failed requests share one acknowledgement"
        );
    }
}

async fn count(db: &DatabaseConnection, sql: &str, id: Uuid) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        sql,
        [id.into()],
    ))
    .await
    .expect("durable state read")
    .expect("count row")
    .try_get::<i64>("", "count")
    .expect("count")
}

/// Committed `password_reset_requested` intents. This count says nothing about SMTP.
async fn issued_events(db: &DatabaseConnection, user: Uuid) -> i64 {
    count(
        db,
        "SELECT COUNT(*) AS count FROM rustycog_outbox_events \
         WHERE event_type = 'password_reset_requested' AND aggregate_id = $1",
        user,
    )
    .await
}

async fn outbox_rows_marked_published(db: &DatabaseConnection, user: Uuid) -> i64 {
    count(
        db,
        "SELECT COUNT(*) AS count FROM rustycog_outbox_events \
         WHERE event_type = 'password_reset_requested' AND aggregate_id = $1 \
         AND status = 'published'",
        user,
    )
    .await
}

async fn reset_tokens(db: &DatabaseConnection, user: Uuid) -> i64 {
    count(
        db,
        "SELECT COUNT(*) AS count FROM password_reset_tokens WHERE user_id = $1",
        user,
    )
    .await
}

/// Wait for the single verified intent to be marked published by this fixture's
/// dispatcher. This is the injected publisher's completion, not broker or SMTP evidence.
async fn wait_for_outbox_publication(db: &DatabaseConnection, user: Uuid) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match outbox_rows_marked_published(db, user).await {
                0 => tokio::time::sleep(Duration::from_millis(100)).await,
                1 => break,
                _ => panic!("the dispatcher must have only one durable reset intent to publish"),
            }
        }
    })
    .await
    .expect("the outbox dispatcher must mark the single reset intent published");
}

/// Stand `seconds` before "now" on the database clock for one normalized address and
/// return the stored anchor.
async fn backdate(
    db: &DatabaseConnection,
    key: &str,
    seconds: u32,
) -> chrono::DateTime<chrono::Utc> {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        format!(
            "UPDATE password_reset_email_cooldowns \
             SET last_issued_at = clock_timestamp() - interval '{seconds} seconds' \
             WHERE normalized_email = $1 RETURNING last_issued_at"
        ),
        [key.to_owned().into()],
    ))
    .await
    .expect("cooldown arrangement")
    .expect("cooldown row for the address")
    .try_get::<chrono::DateTime<chrono::Utc>>("", "last_issued_at")
    .expect("anchor")
}

async fn anchor(db: &DatabaseConnection, key: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT last_issued_at FROM password_reset_email_cooldowns \
         WHERE normalized_email = $1",
        [key.to_owned().into()],
    ))
    .await
    .expect("cooldown read")
    .map(|row| {
        row.try_get::<chrono::DateTime<chrono::Utc>>("", "last_issued_at")
            .expect("anchor")
    })
}

async fn password_account(
    db: &Arc<DatabaseConnection>,
    address: &str,
    username: &str,
) -> fixtures::db::users::UserFixture {
    DbFixtures::create_user_with_email_password(db, address, PASSWORD, Some(username))
        .await
        .expect("password account")
}

/// Eight concurrent eligible requests from one admitted source, plus an unknown and an
/// OAuth-only address: one committed intent, one token, one acknowledgement.
/// At base: eight events.
#[tokio::test]
#[serial]
async fn concurrent_requests_for_one_address_commit_one_intent_and_share_one_acknowledgement() {
    let (fixture, base, client, publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let address = address("cooldown-race");
        let user = password_account(&db, &address, &unique("cdrace")).await;
        let oauth_address = format!("{}@example.com", unique("cooldown-oauth"));
        let (oauth_user, _) = DbFixtures::create_user_with_oauth_provider(
            &db,
            &oauth_address,
            &unique("cdoauth"),
            "github",
        )
        .await
        .expect("OAuth-only account");
        let unknown = format!("{}@example.com", unique("cooldown-unknown"));
        let (_, reference) = request(&client, &base, &unknown).await;
        let mut targets = same_source(&client, &base, &address, 8);
        targets.push((client.clone(), base.clone(), unknown));
        targets.push((client.clone(), base.clone(), oauth_address));
        let replies = race(&targets).await;
        assert_one_acknowledgement(&replies, &reference);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "concurrent eligible requests commit exactly one durable reset intent"
        );
        assert_eq!(
            reset_tokens(db.as_ref(), user.id()).await,
            1,
            "a suppressed request mints no additional reset link"
        );
        assert_eq!(issued_events(db.as_ref(), oauth_user.id()).await, 0);
        assert_eq!(reset_tokens(db.as_ref(), oauth_user.id()).await, 0);
        wait_for_outbox_publication(db.as_ref(), user.id()).await;
        assert_eq!(
            publisher
                .get_password_reset_requested_events()
                .iter()
                .filter(|event| event.aggregate_id == user.id())
                .count(),
            1,
            "one event reaches the injected publisher on the healthy single-dispatcher path"
        );
    })
    .await;
}

/// Two independent app instances share one storage: the limit is not per process.
/// At base: four events.
#[tokio::test]
#[serial]
async fn durable_limit_holds_across_two_app_instances_on_shared_storage() {
    let (fixture, base, client) = Box::pin(setup_test_server())
        .await
        .expect("primary IAM listener");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            // A distinct app and listener against the same writer storage, not the singleton.
            let (replica, replica_client) = Box::pin(setup_test_replica(&fixture))
                .await
                .expect("replica IAM listener");
            assert_ne!(base, replica, "the replica must be a distinct listener");
            let db = fixture.db();
            let address = address("cooldown-replica");
            let user = password_account(&db, &address, &unique("cdreplica")).await;
            let mut targets = Vec::new();
            for index in 0..4 {
                if index % 2 == 0 {
                    targets.push((client.clone(), base.clone(), address.clone()));
                } else {
                    targets.push((replica_client.clone(), replica.clone(), address.clone()));
                }
            }
            let replies = race(&targets).await;
            for (status, _) in &replies {
                assert_eq!(*status, StatusCode::OK);
            }
            assert_eq!(
                issued_events(db.as_ref(), user.id()).await,
                1,
                "the limit holds across instances, so it cannot rely on per-process state"
            );
            assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 1);
        }),
    )
    .await;
}

/// The router limiter is explicitly enabled with a budget that admits every request, as
/// distinct sources would be: issuance is still one. At base: six events.
#[tokio::test]
#[serial]
async fn durable_limit_does_not_depend_on_router_admission() {
    let limits = AuthRateLimitConfig {
        source_limit: 50,
        account_limit: 50,
        ..AuthRateLimitConfig::default()
    };
    let (fixture, base, client) = Box::pin(setup_test_server_with_rate_limits(limits))
        .await
        .expect("IAM listener with the limiter explicitly enabled");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let address = address("cooldown-admission");
        let user = password_account(&db, &address, &unique("cdadmit")).await;
        let replies = race(&same_source(&client, &base, &address, 6)).await;
        for (status, _) in &replies {
            assert_eq!(
                *status,
                StatusCode::OK,
                "admission is not the property under test: every request must be admitted"
            );
        }
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "admitted requests are still limited to one durable reset intent"
        );
        assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 1);
    })
    .await;
}

/// A repeat inside one minute commits no intent and does not move the window; a request a
/// full minute after the last issuance is admitted. At base: two events on the repeat.
#[tokio::test]
#[serial]
async fn repeat_within_one_minute_is_suppressed_without_moving_the_window_then_admitted() {
    let (fixture, base, client, _publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let address = address("cooldown-window");
        let user = password_account(&db, &address, &unique("cdwindow")).await;
        let key = address.to_lowercase();
        let (first, _) = request(&client, &base, &address).await;
        assert_eq!(first, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "the first eligible request is issued"
        );
        let (repeat, _) = request(&client, &base, &address).await;
        assert_eq!(repeat, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "a repeat inside one minute commits no second reset intent"
        );
        assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 1);
        // Authoritative boundary: the durable anchor compared on the database clock.
        let inside = backdate(db.as_ref(), &key, 55).await;
        let (suppressed, _) = request(&client, &base, &address).await;
        assert_eq!(suppressed, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "before the one-minute boundary the window is still closed"
        );
        assert_eq!(
            anchor(db.as_ref(), &key).await,
            Some(inside),
            "a suppressed request must not move the window"
        );
        backdate(db.as_ref(), &key, 65).await;
        let (admitted, _) = request(&client, &base, &address).await;
        assert_eq!(admitted, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            2,
            "after the one-minute boundary a new reset intent is committed"
        );
        assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 2);
        let (third, _) = request(&client, &base, &address).await;
        assert_eq!(third, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            2,
            "an admitted request re-anchors the window"
        );
    })
    .await;
}

/// At second 119 the public request must not start another issuance window.
/// SQL arranges the delivery state; this does not exercise SMTP.
#[tokio::test]
#[serial]
async fn recovery_pause_preserves_issuance_anchor_then_allows_fresh_request_after_expiry() {
    let (fixture, base, client, _publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let address = address("cooldown-recovery");
        let user = password_account(&db, &address, &unique("cdrecovery")).await;
        let first = request(&client, &base, &address).await;
        assert_eq!(first.0, StatusCode::OK);
        assert_eq!(issued_events(&db, user.id()).await, 1);
        assert_eq!(reset_tokens(&db, user.id()).await, 1);

        let state = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE password_reset_email_cooldowns \
                 SET last_issued_at = clock_timestamp() - interval '180 seconds', \
                     delivery_available_at = clock_timestamp() + interval '1 second' \
                 WHERE normalized_email = $1 RETURNING last_issued_at, delivery_available_at",
                [address.as_str().into()],
            ))
            .await
            .expect("arrange second 119")
            .expect("existing recipient row");
        let old_anchor = state
            .try_get::<chrono::DateTime<chrono::Utc>>("", "last_issued_at")
            .expect("old issuance anchor");
        let deadline = state
            .try_get::<chrono::DateTime<chrono::Utc>>("", "delivery_available_at")
            .expect("fixed recovery deadline");
        let interim = request(&client, &base, &address).await;
        assert_one_acknowledgement(&[interim], &first.1);
        let after = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT delivery_available_at = $2 AS unchanged, \
                 clock_timestamp() < $2 AS before_deadline \
                 FROM password_reset_email_cooldowns WHERE normalized_email = $1",
                [address.as_str().into(), deadline.into()],
            ))
            .await
            .expect("read recovery window")
            .expect("recipient row remains");
        assert!(
            after
                .try_get::<bool>("", "before_deadline")
                .expect("timing guard"),
            "setup inconclusive: the HTTP probe crossed the one-second boundary"
        );
        assert_eq!(
            issued_events(&db, user.id()).await,
            1,
            "second 119 must not commit another reset intent during recovery"
        );
        assert_eq!(reset_tokens(&db, user.id()).await, 1);
        assert_eq!(anchor(&db, &address).await, Some(old_anchor));
        assert!(after
            .try_get::<bool>("", "unchanged")
            .expect("deadline guard"));

        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE password_reset_email_cooldowns \
             SET delivery_available_at = clock_timestamp() - interval '1 second' \
             WHERE normalized_email = $1",
            [address.as_str().into()],
        ))
        .await
        .expect("arrange second 121 without resetting issuance");
        let fresh = request(&client, &base, &address).await;
        assert_one_acknowledgement(&[fresh], &first.1);
        assert_eq!(
            issued_events(&db, user.id()).await,
            2,
            "the fresh request at second 121 must issue immediately"
        );
        assert_eq!(reset_tokens(&db, user.id()).await, 2);
        assert_ne!(anchor(&db, &address).await, Some(old_anchor));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn unregistered_reset_event_cannot_claim_or_complete_smtp() {
    let (fixture, _, _, _) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let authority = PostgresResetDeliveryAuthority::new(fixture.db());
        let legacy_event = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        assert!(!authority
            .claim(legacy_event, attempt)
            .await
            .expect("authoritative refusal for an unregistered event"));
        assert!(!authority
            .complete(legacy_event, attempt, ResetDeliveryOutcome::Accepted)
            .await
            .expect("authoritative refusal for an unregistered completion"));
    })
    .await;
}

/// The outbox insert is forced to fail: nothing durable is left, the acknowledgement is
/// unchanged, and the immediate retry is issued. At base: one token left behind.
#[tokio::test]
#[serial]
async fn failed_issuance_rolls_back_and_allows_immediate_retry() {
    let (fixture, base, client, _publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let unknown = address("cooldown-failure-unknown");
    let address = address("cooldown-failure");
    let user = password_account(&db, &address, &unique("cdfailure")).await;
    let (unknown_status, reference) = request(&client, &base, &unknown).await;
    assert_eq!(unknown_status, StatusCode::OK);
    let name = format!("test_reset_outbox_{}", Uuid::new_v4().simple());
    db.execute_raw(Statement::from_string(DatabaseBackend::Postgres, format!(
        "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.aggregate_id = '{}' THEN RAISE EXCEPTION 'test reset outbox failure'; END IF; RETURN NEW; END $$", user.id())))
        .await.expect("fixture-owned SQL failure seam");
    let trigger = db.execute_raw(Statement::from_string(DatabaseBackend::Postgres, format!(
        "CREATE TRIGGER {name} BEFORE INSERT ON rustycog_outbox_events FOR EACH ROW EXECUTE FUNCTION {name}()"))).await;
    if trigger.is_err() {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("DROP FUNCTION {name}()"),
        ))
        .await
        .expect("cleanup unused seam");
        panic!("unable to install fixture-owned reset outbox failure seam");
    }
    let (failed, body) = request(&client, &base, &address).await;
    let durable = (
        issued_events(db.as_ref(), user.id()).await,
        reset_tokens(db.as_ref(), user.id()).await,
    );
    // Remove test-owned objects before assertions, including the unexpected-success case.
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("DROP TRIGGER {name} ON rustycog_outbox_events"),
    ))
    .await
    .expect("cleanup trigger");
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("DROP FUNCTION {name}()"),
    ))
    .await
    .expect("cleanup function");
    assert_eq!(failed, StatusCode::OK);
    assert_one_acknowledgement(&[(failed, body)], &reference);
    assert_eq!(
        durable,
        (0, 0),
        "a failed issuance leaves neither a reset token nor an event"
    );
    let (retry, retry_body) = request(&client, &base, &address).await;
    assert_one_acknowledgement(&[(retry, retry_body)], &reference);
    assert_eq!(
        issued_events(db.as_ref(), user.id()).await,
        1,
        "a failed attempt does not consume the window: the retry is issued"
    );
    assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 1);
    }).await;
}

/// A failed publish is the dispatcher's business: it neither releases the window nor mints
/// a second event, and the retry republishes the same durable event. At base: two events.
#[tokio::test]
#[serial]
async fn failed_publication_is_retried_on_the_same_event_without_a_second_issuance() {
    let (fixture, base, client, publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let address = address("cooldown-retry");
        let user = password_account(&db, &address, &unique("cdretry")).await;
        let (first, _) = request(&client, &base, &address).await;
        assert_eq!(first, StatusCode::OK);
        assert_eq!(issued_events(db.as_ref(), user.id()).await, 1);
        wait_for_outbox_publication(db.as_ref(), user.id()).await;
        let intent = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT event_id, payload_json FROM rustycog_outbox_events \
             WHERE event_type = 'password_reset_requested' AND aggregate_id = $1",
                [user.id().into()],
            ))
            .await
            .expect("outbox read")
            .expect("durable reset event");
        let event_id = intent.try_get::<Uuid>("", "event_id").expect("event id");
        let original_payload = intent
            .try_get::<Value>("", "payload_json")
            .expect("event payload");
        // Represent a publish failure as the dispatcher records it, far from its next attempt.
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE rustycog_outbox_events SET status = 'failed', attempts = 1, \
         next_attempt_at = clock_timestamp() + interval '1 hour', locked_by = NULL, \
         locked_until = NULL, last_error = 'test publish failure' WHERE event_id = $1",
            [event_id.into()],
        ))
        .await
        .expect("failed-publish arrangement");
        let (repeat, _) = request(&client, &base, &address).await;
        assert_eq!(repeat, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), user.id()).await,
            1,
            "a failed publish neither releases the window nor mints a second event"
        );
        // Once due, the dispatcher retries the same durable event.
        publisher.clear_events();
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE rustycog_outbox_events \
         SET next_attempt_at = clock_timestamp() - interval '1 second' WHERE event_id = $1",
            [event_id.into()],
        ))
        .await
        .expect("retry arrangement");
        let retried = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let events = publisher.get_password_reset_requested_events();
                if !events.is_empty() {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the outbox dispatcher must retry the failed event");
        assert_eq!(retried.len(), 1);
        assert_eq!(
            retried[0].event_id, event_id,
            "the retry republishes the same durable event"
        );
        assert_eq!(retried[0].aggregate_id, user.id());
        assert!(
            retried[0]
                .parse_json()
                .is_ok_and(|payload| payload == original_payload),
            "the retry preserves the committed payload without minting another reset link"
        );
        assert_eq!(issued_events(db.as_ref(), user.id()).await, 1);
        assert_eq!(reset_tokens(db.as_ref(), user.id()).await, 1);
        wait_for_outbox_publication(db.as_ref(), user.id()).await;
    })
    .await;
}

/// Guard for STORY-003.01 #1: a reset request never ends a session and never locks the
/// account. Passes at base; it must keep passing.
#[tokio::test]
#[serial]
async fn reset_requests_never_end_sessions_or_lock_the_account() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let address = address("cooldown-session");
            let user = password_account(&db, &address, &unique("cdsession")).await;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({ "email": address, "password": PASSWORD }))
                .send()
                .await?;
            assert_eq!(login.status(), StatusCode::OK);
            browser.remember_cookies(&login)?;
            let valid = "SELECT COUNT(*) AS count FROM iam_browser_session_admission
                     WHERE user_id = $1 AND NOT terminated";
            assert_eq!(count(db.as_ref(), valid, user.id()).await, 1);
            let (admitted, _) = request(&client, &base, &address).await;
            let (suppressed, _) = request(&client, &base, &address).await;
            assert_eq!((admitted, suppressed), (StatusCode::OK, StatusCode::OK));
            assert_eq!(
                count(db.as_ref(), valid, user.id()).await,
                1,
                "a reset request neither ends nor creates sessions"
            );
            let rotated = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            assert_eq!(
                rotated.status(),
                StatusCode::NO_CONTENT,
                "the earlier session can still renew"
            );
            browser.remember_cookies(&rotated)?;
            assert_eq!(count(db.as_ref(), valid, user.id()).await, 1);
            let mut fresh_browser = BrowserSession::new(client, &base)?;
            let signed_in = fresh_browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({ "email": address, "password": PASSWORD }))
                .send()
                .await?;
            assert_eq!(
                signed_in.status(),
                StatusCode::OK,
                "the account is not locked and the password is unchanged"
            );
            let renewed_again = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            assert_eq!(renewed_again.status(), StatusCode::NO_CONTENT);
            Ok(())
        }),
    )
    .await
}

/// Address variants share one window, while a distinct address for the same user does not.
/// At base: both case variants issue an event.
#[tokio::test]
#[serial]
async fn case_variants_of_one_address_share_one_window() {
    let (fixture, base, client, _publisher) = Box::pin(setup_test_server_with_mock_events())
        .await
        .expect("IAM HTTP/Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let mixed = format!("Cooldown-Victim-{}@Example.com", Uuid::new_v4().simple());
        let lower = mixed.to_lowercase();
        let first = password_account(&db, &mixed, &unique("cdmixed")).await;
        let second = password_account(&db, &lower, &unique("cdlower")).await;
        let (one, _) = request(&client, &base, &mixed).await;
        assert_eq!(one, StatusCode::OK);
        assert_eq!(issued_events(db.as_ref(), first.id()).await, 1);
        let (two, _) = request(&client, &base, &lower).await;
        assert_eq!(two, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), second.id()).await,
            0,
            "addresses differing only by case share one durable issuance window"
        );
        let alias = address("cooldown-distinct-alias");
        DbFixtures::user_email()
            .user_id(first.id())
            .email(&alias)
            .with_verified(true)
            .commit(db.clone())
            .await
            .expect("distinct address for first account");
        let (alias_status, _) = request(&client, &base, &alias).await;
        assert_eq!(alias_status, StatusCode::OK);
        assert_eq!(
            issued_events(db.as_ref(), first.id()).await,
            2,
            "the limit is per address, not per user or global"
        );
        backdate(db.as_ref(), &lower, 65).await;
        let (three, _) = request(&client, &base, &lower).await;
        assert_eq!(three, StatusCode::OK);
        assert_eq!(issued_events(db.as_ref(), second.id()).await, 1);
        assert_eq!(issued_events(db.as_ref(), first.id()).await, 2);
    })
    .await;
}
