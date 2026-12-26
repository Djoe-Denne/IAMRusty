//! Email/password authentication and public email verification through current routes.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;

use anyhow::{ensure, Context as _};
use browser_session_client::{error, no_authenticated_cookie, BrowserSession};
use reqwest::{Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const PASSWORD: &str = "Browser-Email-Password1a!";

#[tokio::test]
#[serial]
async fn browser_rejects_malformed_and_duplicate_registration_and_incomplete_sign_in(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let registered_email = "registered-browser@example.com";
            fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                registered_email,
                PASSWORD,
                Some("registeredbrowser"),
            )
            .await?;
            let cases = [
                (
                    "signup",
                    json!({"email": "not-an-email", "password": PASSWORD}),
                ),
                (
                    "signup",
                    json!({"email": "weak@example.com", "password": "short"}),
                ),
                (
                    "signup",
                    json!({"email": registered_email, "password": PASSWORD}),
                ),
                ("signup", json!({"email": "absent-password@example.com"})),
                ("signup", json!({"password": PASSWORD})),
                ("signup", json!({})),
                ("password", json!({"email": registered_email})),
                ("password", json!({"password": PASSWORD})),
                ("password", json!({})),
            ];
            let mut common_refusal = None;
            for (operation, body) in cases {
                let mut browser = BrowserSession::new(client.clone(), &base)?;
                let response = browser
                    .signed(Method::POST, operation)
                    .await?
                    .json(&body)
                    .send()
                    .await?;
                no_authenticated_cookie(&response)?;
                let refusal = error(response, StatusCode::BAD_REQUEST, "invalid_request").await?;
                if let Some(expected) = &common_refusal {
                    ensure!(
                        &refusal == expected,
                        "input refusal must not disclose account state"
                    );
                } else {
                    common_refusal = Some(refusal);
                }
            }
            Ok(())
        }),
    )
    .await
}

async fn seed_email(
    db: &std::sync::Arc<DatabaseConnection>,
    username: &str,
    email: &str,
    verified: bool,
) -> anyhow::Result<()> {
    let user = fixtures::DbFixtures::user()
        .username(username)
        .commit(db.clone())
        .await?;
    fixtures::DbFixtures::user_email()
        .user_id(user.id())
        .email(email)
        .with_primary(true)
        .with_verified(verified)
        .commit(db.clone())
        .await?;
    Ok(())
}

async fn seed_verification(
    db: &DatabaseConnection,
    email: &str,
    token: &str,
    valid: bool,
) -> anyhow::Result<Uuid> {
    let id = Uuid::new_v4();
    let hours = if valid { 1_i32 } else { -1 };
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO user_email_verification (id, email, token_digest, expires_at, created_at, address_id, user_id)
         SELECT $1, email, $3, NOW() + make_interval(hours => $4), NOW() - INTERVAL '2 hours', id, user_id
           FROM user_emails WHERE email = $2",
        [id.into(), email.into(), iam_domain::entity::email_verification::EmailVerification::digest(token).into(), hours.into()],
    )).await?;
    Ok(id)
}

async fn verify(
    client: &Client,
    base: &str,
    email: &str,
    token: &str,
    expected: StatusCode,
) -> anyhow::Result<()> {
    let response = client
        .post(format!("{base}/api/auth/verify"))
        .json(&serde_json::json!({ "email": email, "token": token }))
        .send()
        .await?;
    ensure!(
        response.status() == expected,
        "email verification returned {}",
        response.status()
    );
    no_authenticated_cookie(&response)?;
    let body: Value = response.json().await?;
    if expected.is_success() {
        ensure!(body["message"].is_string());
    } else {
        ensure!(body.get("error").is_some() || body["message"].is_string());
    }
    Ok(())
}

#[tokio::test]
#[serial]
async fn public_verification_checks_email_token_lifetime_and_consumes_only_a_valid_token(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "verify-browser@example.com";
            let expired = "expired-verification@example.com";
            let token = "current-verification-fixture";
            let expired_token = "expired-verification-fixture";
            seed_email(&db, "verifybrowser", email, false).await?;
            seed_email(&db, "expiredverification", expired, false).await?;
            let id = seed_verification(&db, email, token, true).await?;
            let expired_id = seed_verification(&db, expired, expired_token, false).await?;
            let digest = iam_domain::entity::email_verification::EmailVerification::digest(token);
            for (address, proof, status) in [
                (email, "wrong-verification-fixture", StatusCode::BAD_REQUEST),
                (email, digest.as_str(), StatusCode::BAD_REQUEST),
                (expired, expired_token, StatusCode::BAD_REQUEST),
                (
                    "unknown-verification@example.com",
                    token,
                    StatusCode::NOT_FOUND,
                ),
                (email, token, StatusCode::OK),
                (email, token, StatusCode::BAD_REQUEST),
            ] {
                verify(&client, &base, address, proof, status).await?;
            }
            for payload in [
                serde_json::json!({}),
                serde_json::json!({ "email": email }),
                serde_json::json!({ "token": token }),
            ] {
                let response = client
                    .post(format!("{base}/api/auth/verify"))
                    .json(&payload)
                    .send()
                    .await?;
                ensure!(
                    response.status() == StatusCode::BAD_REQUEST
                        || response.status() == StatusCode::UNPROCESSABLE_ENTITY
                );
            }
            // Legacy GET with token in URL must be refused (405 Method Not Allowed).
            let legacy_get = client
                .get(format!("{base}/api/auth/verify"))
                .query(&[("email", email), ("token", token)])
                .send()
                .await?;
            ensure!(legacy_get.status() == StatusCode::METHOD_NOT_ALLOWED);
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT
               (SELECT is_verified FROM user_emails WHERE email=$1) AS verified,
               (SELECT is_verified FROM user_emails WHERE email=$2) AS expired_verified,
               EXISTS (SELECT 1 FROM user_email_verification WHERE id=$3 AND consumed_at IS NOT NULL) AS valid_token_consumed,
               EXISTS (SELECT 1 FROM user_email_verification WHERE id=$4 AND consumed_at IS NULL) AS expired_token_exists",
                    [email.into(), expired.into(), id.into(), expired_id.into()],
                ))
                .await?
                .context("verification state")?;
            ensure!(row.try_get::<bool>("", "verified")?);
            ensure!(!row.try_get::<bool>("", "expired_verified")?);
            ensure!(row.try_get::<bool>("", "valid_token_consumed")?);
            ensure!(row.try_get::<bool>("", "expired_token_exists")?);
            Ok(())
        }),
    )
    .await
}
