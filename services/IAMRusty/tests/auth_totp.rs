//! STORY-004: browser login, the account-owned enrollment HTTP routes, and
//! one-time factor consumption against real PostgreSQL.

#[path = "support/authenticator_change.rs"]
mod authenticator_change;
#[path = "support/browser_gateway.rs"]
mod browser_gateway;
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;
#[path = "support/totp_app_oracle.rs"]
mod totp_app_oracle;
#[path = "support/totp_regressions.rs"]
mod totp_regressions;
mod utils;

use anyhow::{ensure, Context as _};
use axum::{body::to_bytes, response::Response};
use browser_gateway::{AdmittedAccount, BrowserGateway, GATEWAY_SAN};
use browser_session_client::{
    check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
};
use common::TestFixture;
use fixtures::DbFixtures;
use reqwest::{header, Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use std::sync::Arc;
use totp_app_oracle::{code, seed_from_uri, usable_step};
use uuid::Uuid;

const ENROLLMENT: &str = "/api/me/totp/enrollment";
const FACTOR_STATUS: &str = "/api/me/totp";
const EMAIL: &str = "totp-enrollment@example.com";
const PASSWORD: &str = "IsolatedTotpTest123!";
const WRONG_PASSWORD: &str = "IsolatedWrongPassword123!";

async fn setup() -> anyhow::Result<(TestFixture, String, Client, BrowserGateway)> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        |config| config.auth.mesh.trusted_gateway_san = GATEWAY_SAN.into(),
        std::convert::identity,
    ))
    .await?;
    let gateway = BrowserGateway::for_listener(&base);
    Ok((fixture, base, client, gateway))
}

#[tokio::test]
#[serial_test::serial]
async fn totp_enrollment_is_optional_and_rejected_confirmation_stays_inactive() -> anyhow::Result<()>
{
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let owner = DbFixtures::create_user_with_email_password(
                &fixture.db(),
                EMAIL,
                PASSWORD,
                Some("totpenrollment"),
            )
            .await?;
            let account = password_session(&client, &base, owner.id()).await?;

            assert_eq!(
                gateway
                    .request(Method::GET, FACTOR_STATUS, None, None)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                gateway
                    .request(Method::HEAD, FACTOR_STATUS, Some(&account), None)
                    .await
                    .status(),
                StatusCode::METHOD_NOT_ALLOWED
            );
            assert_eq!(
                gateway
                    .request(Method::GET, "/api/me/totp?alias=1", Some(&account), None)
                    .await
                    .status(),
                StatusCode::BAD_REQUEST
            );
            check_factor_status(&gateway, &account, false).await?;
            let (id, seed) = begin(&gateway, &account).await?;
            check_factor_status(&gateway, &account, false).await?;
            assert_eq!(
                gateway
                    .request(Method::POST, ENROLLMENT, None, None)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            password_session(&client, &base, owner.id()).await?;

            let step = usable_step(None).await?;
            assert_eq!(
                confirm(
                    &gateway,
                    &account,
                    id,
                    PASSWORD,
                    &different_code(&seed, step)
                )
                .await
                .status(),
                StatusCode::UNAUTHORIZED
            );
            password_session(&client, &base, owner.id()).await?;
            check_factor_status(&gateway, &account, false).await?;
            let valid = code(&seed, usable_step(None).await?);
            assert_eq!(
                confirm(&gateway, &account, id, WRONG_PASSWORD, &valid)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            password_session(&client, &base, owner.id()).await?;

            let path = format!("{ENROLLMENT}/{id}");
            assert_eq!(
                gateway
                    .request(Method::DELETE, &path, Some(&account), None)
                    .await
                    .status(),
                StatusCode::NO_CONTENT
            );
            let valid = code(&seed, usable_step(None).await?);
            assert_eq!(
                confirm(&gateway, &account, id, PASSWORD, &valid)
                    .await
                    .status(),
                StatusCode::NOT_FOUND
            );
            password_session(&client, &base, owner.id()).await?;
            check_factor_status(&gateway, &account, false).await
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn totp_activation_gates_password_sessions_and_consumes_each_app_step_once(
) -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = DbFixtures::create_user_with_email_password(
                &db,
                EMAIL,
                PASSWORD,
                Some("totpsession"),
            )
            .await?;
            let account = password_session(&client, &base, owner.id()).await?;
            let initial_count = session_count(&db, owner.id(), None).await?;
            assert_eq!(initial_count, 1, "one password-only control session");
            let (replica, replica_client) = Box::pin(factor_replica(&fixture, &base)).await?;
            let (id, seed) = begin(&gateway, &account).await?;
            let (_, wrong_before) = password(&client, &base, EMAIL, WRONG_PASSWORD).await?;
            let wrong_before = error(
                wrong_before,
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
            )
            .await?;

            let activation_step = usable_step(None).await?;
            let initial_code = code(&seed, activation_step);
            activate_with_backup(&gateway, &account, id, &initial_code).await?;
            check_factor_status(&gateway, &account, true).await?;

            let (_, wrong_after) = password(&client, &base, EMAIL, WRONG_PASSWORD).await?;
            let wrong_after =
                error(wrong_after, StatusCode::UNAUTHORIZED, "invalid_credentials").await?;
            ensure!(
                wrong_before == wrong_after,
                "bad password must not disclose enrollment"
            );

            let mut left = pending_factor(&client, &base, EMAIL).await?;
            let mut right = pending_factor_at(&replica_client, &replica, &base, EMAIL).await?;
            error(
                factor(&mut right, &initial_code).await?,
                StatusCode::BAD_REQUEST,
                "invalid_code",
            )
            .await?;
            let mut step = usable_step(Some(activation_step)).await?;
            if code(&seed, step) == initial_code {
                step = usable_step(Some(step)).await?;
            }
            let fresh = code(&seed, step);
            ensure!(fresh != initial_code, "distinct app-step control");
            error(
                factor(&mut right, &different_code(&seed, step)).await?,
                StatusCode::BAD_REQUEST,
                "invalid_code",
            )
            .await?;
            assert_eq!(session_count(&db, owner.id(), None).await?, initial_count);

            // Independent IAM listeners race for one step on the same writer.
            let (left_result, right_result) =
                tokio::try_join!(factor(&mut left, &fresh), factor(&mut right, &fresh))?;
            let (mut winner, accepted, denied) = if left_result.status() == StatusCode::OK {
                (left, left_result, right_result)
            } else {
                (right, right_result, left_result)
            };
            check_status(
                &accepted,
                StatusCode::OK,
                "one TOTP browser must authenticate",
            )?;
            winner.remember_cookies(&accepted)?;
            assert_account(&mut winner, &base, owner.id()).await?;
            error(denied, StatusCode::BAD_REQUEST, "invalid_code").await?;
            let mut replay = pending_factor(&client, &base, EMAIL).await?;
            error(
                factor(&mut replay, &fresh).await?,
                StatusCode::BAD_REQUEST,
                "invalid_code",
            )
            .await?;

            assert_eq!(
                session_count(&db, owner.id(), None).await?,
                initial_count + 1
            );
            let digest = winner.session_digest()?;
            assert_eq!(session_count(&db, owner.id(), Some(&digest)).await?, 1);
            Ok(())
        }),
    )
    .await
}

async fn factor_replica(fixture: &TestFixture, base: &str) -> anyhow::Result<(String, Client)> {
    let db = fixture.db();
    let totp_key = common::listener_leases()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|lease| Arc::ptr_eq(&lease.fixture_db, &db))
        .and_then(|lease| lease.config.totp_key_file.clone())
        .context("primary listener TOTP key path")?;
    browser_tls::setup_browser_tls_replica(fixture, base, |config| {
        config.totp_key_file = Some(totp_key);
    })
    .await
}

async fn activate_with_backup(
    gateway: &BrowserGateway,
    account: &AdmittedAccount,
    id: Uuid,
    initial_code: &str,
) -> anyhow::Result<String> {
    let activated = confirm(gateway, account, id, PASSWORD, initial_code).await;
    assert_eq!(activated.status(), StatusCode::OK);
    assert_eq!(activated.headers()[header::CACHE_CONTROL], "no-store");
    let activation = response_json(activated).await?;
    let backup = activation["recovery_code"]
        .as_str()
        .filter(|v| v.len() == 43)
        .context("activation must offer a single-use recovery code")?;
    Ok(backup.to_owned())
}

async fn check_factor_status(
    gateway: &BrowserGateway,
    account: &AdmittedAccount,
    enabled: bool,
) -> anyhow::Result<()> {
    let response = gateway
        .request(Method::GET, FACTOR_STATUS, Some(account), None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let body = response_json(response).await?;
    ensure!(
        body == json!({"enabled": enabled, "enrollment_available": !enabled}),
        "factor status must not expose provisioning material"
    );
    Ok(())
}

async fn begin(
    gateway: &BrowserGateway,
    account: &AdmittedAccount,
) -> anyhow::Result<(Uuid, [u8; 20])> {
    let response = gateway
        .request(Method::POST, ENROLLMENT, Some(account), None)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let pending = response_json(response).await?;
    let id = pending["enrollment_id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .context("provisioning needs an enrollment identifier")?;
    let uri = pending["otpauth_uri"]
        .as_str()
        .context("missing provisioning URI")?;
    Ok((id, seed_from_uri(uri)?))
}

async fn confirm(
    gateway: &BrowserGateway,
    account: &AdmittedAccount,
    id: Uuid,
    password: &str,
    code: &str,
) -> Response {
    gateway
        .request(
            Method::POST,
            "/api/me/totp/enrollment/confirm",
            Some(account),
            Some(json!({"enrollment_id": id, "code": code, "current_password": password})),
        )
        .await
}

async fn response_json(response: Response) -> anyhow::Result<Value> {
    let body = to_bytes(response.into_body(), 4096).await?;
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("invalid TOTP fixture response"))
}

async fn password(
    client: &Client,
    base: &str,
    email: &str,
    password: &str,
) -> anyhow::Result<(BrowserSession, reqwest::Response)> {
    password_at(client, base, base, email, password).await
}

async fn password_at(
    client: &Client,
    listener: &str,
    public_base: &str,
    email: &str,
    password: &str,
) -> anyhow::Result<(BrowserSession, reqwest::Response)> {
    let mut browser = BrowserSession::at_listener(client.clone(), listener, public_base)?;
    let response = browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?;
    Ok((browser, response))
}

async fn password_session(
    client: &Client,
    base: &str,
    owner: Uuid,
) -> anyhow::Result<AdmittedAccount> {
    let (mut browser, response) = password(client, base, EMAIL, PASSWORD).await?;
    accept_session(&mut browser, response, base, owner).await
}

async fn accept_session(
    browser: &mut BrowserSession,
    response: reqwest::Response,
    base: &str,
    owner: Uuid,
) -> anyhow::Result<AdmittedAccount> {
    check_status(&response, StatusCode::OK, "password-only control session")?;
    browser.remember_cookies(&response)?;
    assert_account(browser, base, owner).await
}

async fn assert_account(
    browser: &mut BrowserSession,
    issuer: &str,
    owner: Uuid,
) -> anyhow::Result<AdmittedAccount> {
    let response = browser.signed(Method::GET, "account").await?.send().await?;
    check_status(&response, StatusCode::OK, "admitted account read")?;
    let account = AdmittedAccount::from_browser_read(issuer, &safe_json(response).await?);
    assert_eq!(account.subject(), owner);
    Ok(account)
}

async fn pending_factor(
    client: &Client,
    base: &str,
    email: &str,
) -> anyhow::Result<BrowserSession> {
    pending_factor_at(client, base, base, email).await
}

async fn pending_factor_at(
    client: &Client,
    listener: &str,
    public_base: &str,
    email: &str,
) -> anyhow::Result<BrowserSession> {
    let (mut browser, response) =
        password_at(client, listener, public_base, email, PASSWORD).await?;
    check_status(
        &response,
        StatusCode::ACCEPTED,
        "correct password requires TOTP",
    )?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    ensure!(!browser.has_session());
    ensure!(safe_json(response).await? == json!({"state": "mfa_required", "method": "totp"}));
    Ok(browser)
}

async fn factor(browser: &mut BrowserSession, code: &str) -> anyhow::Result<reqwest::Response> {
    Ok(browser
        .signed(Method::POST, "mfa")
        .await?
        .json(&json!({"code": code}))
        .send()
        .await?)
}

fn different_code(seed: &[u8; 20], step: u64) -> String {
    let nearby: Vec<_> = (step.saturating_sub(2)..=step + 2)
        .map(|step| code(seed, step))
        .collect();
    (0..=nearby.len())
        .map(|candidate| format!("{candidate:06}"))
        .find(|candidate| !nearby.contains(candidate))
        .expect("more invalid candidates than nearby app codes")
}

async fn session_count(
    db: &DatabaseConnection,
    owner: Uuid,
    digest: Option<&str>,
) -> anyhow::Result<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS n FROM iam_browser_session_admission
         WHERE user_id = $1 AND NOT terminated AND ($2::text IS NULL OR reference_hash = $2)",
            [owner.into(), digest.map(str::to_owned).into()],
        ))
        .await?
        .context("missing browser session count")?;
    Ok(row.try_get("", "n")?)
}
