//! Browser registration continuations are private, bounded and single-use.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;

use anyhow::{ensure, Context as _};
use browser_session_client::{
    check_status, error, no_authenticated_cookie, safe_json, BrowserSession,
};
use reqwest::{Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;
use serial_test::serial;

const PASSWORD: &str = "DraftRegistration1a!";

async fn signup(client: Client, base: &str, email: &str) -> anyhow::Result<BrowserSession> {
    let mut browser = BrowserSession::new(client, base)?;
    let response = browser
        .signed(Method::POST, "signup")
        .await?
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await?;
    check_status(&response, StatusCode::ACCEPTED, "start registration")?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    ensure!(safe_json(response).await? == json!({"state": "username_required"}));
    Ok(browser)
}

async fn registration_state(
    db: &DatabaseConnection,
    email: &str,
) -> anyhow::Result<(Option<String>, i64)> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT u.username, (SELECT count(*) FROM rustycog_outbox_events
         WHERE event_type='user_signed_up' AND aggregate_id=u.id) AS signups
         FROM users u JOIN user_emails e ON e.user_id=u.id WHERE e.email=$1",
            [email.into()],
        ))
        .await?
        .context("expected persisted registration draft")?;
    Ok((row.try_get("", "username")?, row.try_get("", "signups")?))
}

#[tokio::test]
#[serial]
async fn proof_is_bound_to_one_draft_and_a_successful_completion_cannot_be_replayed(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let first = "first-registration@example.com";
            let second = "second-registration@example.com";
            let mut owner = signup(client.clone(), &base, first).await?;
            let mut other = signup(client.clone(), &base, second).await?;
            let mut misbound = other
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "crosseddraft"}))
                .build()?;
            let completion = owner
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "Browser-Draft_1"}));
            let saved = completion
                .try_clone()
                .context("replayable test request")?
                .build()?;
            misbound
                .headers_mut()
                .insert("DPoP", saved.headers()["DPoP"].clone());
            error(
                client.execute(misbound).await?,
                StatusCode::UNAUTHORIZED,
                "session_unavailable",
            )
            .await?;
            assert_eq!(registration_state(&db, first).await?, (None, 0));
            assert_eq!(registration_state(&db, second).await?, (None, 0));
            let completed = completion.send().await?;
            check_status(
                &completed,
                StatusCode::ACCEPTED,
                "complete owned registration",
            )?;
            no_authenticated_cookie(&completed)?;
            ensure!(safe_json(completed).await? == json!({"state": "verification_required"}));
            error(
                client.execute(saved).await?,
                StatusCode::CONFLICT,
                "flow_unavailable",
            )
            .await?;
            assert_eq!(
                registration_state(&db, first).await?,
                (Some("Browser-Draft_1".into()), 1)
            );
            assert_eq!(registration_state(&db, second).await?, (None, 0));
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial]
async fn invalid_input_and_expired_draft_do_not_complete_registration() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "expired-browser-registration@example.com";
            let mut browser = signup(client, &base, email).await?;
            let invalid = [
                json!({}),
                json!({"username":"ab"}),
                json!({"username":"a".repeat(51)}),
                json!({"username":"123"}),
                json!({"username":"user.name"}),
                json!({"username":"user name"}),
                json!({"username":"user@name"}),
                json!({"username":"user&name"}),
                json!({"username":"user<>name"}),
                json!({"username":"validname", "registration_token":"no-public-token-field"}),
            ];
            for body in invalid {
                let response = browser
                    .signed(Method::POST, "signup/complete")
                    .await?
                    .json(&body)
                    .send()
                    .await?;
                error(response, StatusCode::BAD_REQUEST, "invalid_request").await?;
            }
            let completion = browser
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "expiredname"}));
            let expired = db
                .execute_unprepared(
                    "UPDATE iam_browser_states SET
               created_at=NOW()-INTERVAL '11 minutes',
               expires_at=NOW()-INTERVAL '1 minute',
               idle_expires_at=NOW()-INTERVAL '1 minute'
             WHERE kind='signup_pending'",
                )
                .await?;
            assert_eq!(expired.rows_affected(), 1);
            error(
                completion.send().await?,
                StatusCode::CONFLICT,
                "flow_unavailable",
            )
            .await?;
            assert_eq!(registration_state(&db, email).await?, (None, 0));
            Ok(())
        }),
    )
    .await
}
