//! STORY-004: enrollment lifecycle, durable account limit, and keyless listener.

use super::{
    accept_session, begin, code, confirm, different_code, factor, password, password_at,
    password_session, pending_factor, pending_factor_at, response_json, session_count, setup,
    usable_step, EMAIL, ENROLLMENT, FACTOR_STATUS, PASSWORD,
};
use crate::{
    browser_gateway::{AdmittedAccount, BrowserGateway, GATEWAY_SAN},
    browser_session_client::error,
    browser_tls::setup_browser_tls_replica,
    fixture_cleanup,
    fixtures::DbFixtures,
};
use anyhow::{ensure, Context as _};
use axum::response::Response;
use reqwest::{header, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

const ATTEMPT_LIMIT: i32 = 5;

#[tokio::test]
#[serial_test::serial]
async fn active_setup_cannot_restart_or_cancel_and_expired_setup_cannot_activate(
) -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let owner = owner_id(&db, "totpregressionstate").await?;
        let account = password_session(&client, &base, owner).await?;
        let (expired, seed) = begin(&gateway, &account).await?;
        let malformed = "totp-malformed-fixture-sentinel";
        assert_denial(
            confirm(&gateway, &account, expired, PASSWORD, malformed).await,
            StatusCode::UNPROCESSABLE_ENTITY, "invalid_totp_confirmation", &[malformed],
        ).await?;
        let arranged = db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE totp_credentials SET expires_at = NOW() - INTERVAL '1 minute'
             WHERE user_id = $1 AND enrollment_id = $2 AND last_used_step IS NULL AND expires_at > NOW()",
            [owner.into(), expired.into()],
        )).await?;
        ensure!(arranged.rows_affected() == 1, "expire the actual pending enrollment");

        let expired_code = code(&seed, usable_step(None).await?);
        assert_denial(
            confirm(&gateway, &account, expired, PASSWORD, &expired_code).await,
            StatusCode::NOT_FOUND, "enrollment_not_found", &[&expired_code],
        ).await?;
        let account = password_session(&client, &base, owner).await?;
        let (active, _) = activate(&gateway, &account).await?;
        let baseline = session_count(&db, owner, None).await?;
        assert_denial(
            gateway.request(Method::POST, ENROLLMENT, Some(&account), None).await,
            StatusCode::CONFLICT, "enrollment_not_available", &[],
        ).await?;
        assert_denial(
            gateway.request(Method::DELETE, &format!("{ENROLLMENT}/{active}"), Some(&account), None).await,
            StatusCode::NOT_FOUND, "enrollment_not_found", &[],
        ).await?;
        pending_factor(&client, &base, EMAIL).await?;
        let retained = db.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT last_used_step FROM totp_credentials
             WHERE user_id = $1 AND enrollment_id = $2 AND last_used_step IS NOT NULL",
            [owner.into(), active.into()],
        )).await?;
        ensure!(retained.is_some(), "rejected mutations must retain the active enrollment");
        ensure!(session_count(&db, owner, None).await? == baseline, "no password-only session after activation");
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn next_totp_submission_at_the_resolved_account_limit_cannot_issue_session(
) -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let owner = owner_id(&db, "totpregressionbudget").await?;
        let alias = "totp-budget-alias@example.com";
        DbFixtures::user_email().user_id(owner).email(alias).with_verified(true).commit(db.clone()).await?;
        let (mut alias_browser, alias_login) = password(&client, &base, alias, PASSWORD).await?;
        accept_session(&mut alias_browser, alias_login, &base, owner).await?;
        let account = password_session(&client, &base, owner).await?;
        let (active, seed) = activate(&gateway, &account).await?;
        let baseline = session_count(&db, owner, None).await?;
        let mut primary = pending_factor(&client, &base, EMAIL).await?;
        let mut alternate = pending_factor(&client, &base, alias).await?;

        // Arrange the account just below its durable limit without a request burst.
        let arranged = db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE totp_credentials
             SET last_used_step = 0, login_window_started_at = NOW(), login_attempts = $3
             WHERE user_id = $1 AND enrollment_id = $2 AND last_used_step IS NOT NULL AND login_attempts = 0",
            [owner.into(), active.into(), (ATTEMPT_LIMIT - 1).into()],
        )).await?;
        ensure!(arranged.rows_affected() == 1, "position the actual active account below its limit");
        let step = usable_step(None).await?;
        let invalid = different_code(&seed, step);
        assert_browser_denial(factor(&mut primary, &invalid).await?, StatusCode::BAD_REQUEST, "invalid_code", &[&invalid]).await?;
        assert_attempt_state(&db, owner, active).await?;
        ensure!(session_count(&db, owner, None).await? == baseline, "invalid code must be sessionless");

        let fresh = code(&seed, step);
        let throttled = factor(&mut alternate, &fresh).await?;
        ensure!(throttled.headers().contains_key(header::RETRY_AFTER));
        assert_browser_denial(throttled, StatusCode::TOO_MANY_REQUESTS, "too_many_attempts", &[&fresh]).await?;
        assert_attempt_state(&db, owner, active).await?;
        ensure!(session_count(&db, owner, None).await? == baseline, "throttled valid code must be sessionless");
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn listener_without_a_totp_key_cannot_enroll_or_issue_a_protected_password_session(
) -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let protected = owner_id(&db, "totpregressionprotected").await?;
            let account = password_session(&client, &base, protected).await?;
            let (id, seed) = activate(&gateway, &account).await?;
            let arranged = db
                .execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "UPDATE totp_credentials SET last_used_step = 0
             WHERE user_id = $1 AND enrollment_id = $2 AND last_used_step > 0",
                    [protected.into(), id.into()],
                ))
                .await?;
            ensure!(
                arranged.rows_affected() == 1,
                "retain an active factor with a fresh step available"
            );
            let baseline = session_count(&db, protected, None).await?;
            let eligible_email = "totp-no-key-eligible@example.com";
            let eligible = DbFixtures::create_user_with_email_password(
                &db,
                eligible_email,
                PASSWORD,
                Some("totpregressioneligible"),
            )
            .await?
            .id();
            let (keyless, keyless_client) =
                Box::pin(setup_browser_tls_replica(&fixture, &base, |config| {
                    config.auth.mesh.trusted_gateway_san = GATEWAY_SAN.into();
                    config.totp_key_file = None;
                }))
                .await?;
            let keyless_gateway = BrowserGateway::for_listener(&keyless);
            let (mut browser, login) =
                password_at(&keyless_client, &keyless, &base, eligible_email, PASSWORD).await?;
            let account = accept_session(&mut browser, login, &base, eligible).await?;
            ensure!(
                session_count(&db, eligible, None).await? == 1,
                "unprotected control must persist"
            );
            let status = keyless_gateway
                .request(Method::GET, FACTOR_STATUS, Some(&account), None)
                .await;
            ensure!(status.status() == StatusCode::OK);
            ensure!(status
                .headers()
                .get(header::CACHE_CONTROL)
                .is_some_and(|value| value == "no-store"));
            ensure!(
                response_json(status).await?
                    == json!({"enabled": false, "enrollment_available": false})
            );
            assert_denial(
                keyless_gateway
                    .request(Method::POST, ENROLLMENT, Some(&account), None)
                    .await,
                StatusCode::SERVICE_UNAVAILABLE,
                "totp_unavailable",
                &[],
            )
            .await?;
            let unexpected = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT user_id FROM totp_credentials WHERE user_id = $1",
                    [eligible.into()],
                ))
                .await?;
            ensure!(
                unexpected.is_none(),
                "keyless listener must not create pending credentials"
            );

            let mut denied = pending_factor_at(&keyless_client, &keyless, &base, EMAIL).await?;
            let mut control = pending_factor(&client, &base, EMAIL).await?;
            let app_code = code(&seed, usable_step(None).await?);
            assert_browser_denial(
                factor(&mut denied, &app_code).await?,
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication_unavailable",
                &[&app_code],
            )
            .await?;
            ensure!(
                session_count(&db, protected, None).await? == baseline,
                "keyless listener must not persist a protected session"
            );
            let accepted = factor(&mut control, &app_code).await?;
            accept_session(&mut control, accepted, &base, protected).await?;
            ensure!(
                session_count(&db, protected, None).await? == baseline + 1,
                "keyed listener must still accept the unconsumed proof"
            );
            Ok(())
        }),
    )
    .await
}

async fn owner_id(db: &std::sync::Arc<DatabaseConnection>, username: &str) -> anyhow::Result<Uuid> {
    Ok(
        DbFixtures::create_user_with_email_password(db, EMAIL, PASSWORD, Some(username))
            .await?
            .id(),
    )
}

async fn activate(
    gateway: &BrowserGateway,
    account: &AdmittedAccount,
) -> anyhow::Result<(Uuid, [u8; 20])> {
    let (id, seed) = begin(gateway, account).await?;
    let app_code = code(&seed, usable_step(None).await?);
    let response = confirm(gateway, account, id, PASSWORD, &app_code).await;
    ensure!(
        response.status() == StatusCode::NO_CONTENT,
        "fixture activation failed (got {})",
        response.status()
    );
    Ok((id, seed))
}

async fn assert_attempt_state(
    db: &DatabaseConnection,
    owner: Uuid,
    id: Uuid,
) -> anyhow::Result<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT login_attempts, last_used_step FROM totp_credentials
         WHERE user_id = $1 AND enrollment_id = $2",
            [owner.into(), id.into()],
        ))
        .await?
        .context("writer attempt state absent")?;
    ensure!(
        row.try_get::<i32>("", "login_attempts")? == ATTEMPT_LIMIT
            && row.try_get::<i64>("", "last_used_step")? == 0,
        "account must reach and stay at its limit without consuming an app step"
    );
    Ok(())
}

async fn assert_denial(
    response: Response,
    status: StatusCode,
    code: &str,
    sentinels: &[&str],
) -> anyhow::Result<()> {
    ensure!(
        response.status() == status,
        "{code}: expected {status}, got {}",
        response.status()
    );
    ensure!(!response.headers().contains_key(header::SET_COOKIE));
    let body = response_json(response).await?;
    ensure!(
        body.as_object().is_some_and(|fields| fields.len() == 1)
            && body["error"]
                .as_object()
                .is_some_and(|fields| fields.len() == 3)
            && body["error"]["error_code"] == code
            && body["error"]["status"] == status.as_u16()
            && body["error"]["message"].is_string(),
        "denial must use the closed TOTP error envelope"
    );
    assert_redacted(&body, sentinels)
}

async fn assert_browser_denial(
    response: reqwest::Response,
    status: StatusCode,
    code: &str,
    sentinels: &[&str],
) -> anyhow::Result<()> {
    ensure!(!response.headers().contains_key(header::SET_COOKIE));
    assert_redacted(&error(response, status, code).await?, sentinels)
}

fn assert_redacted(body: &Value, sentinels: &[&str]) -> anyhow::Result<()> {
    let body = body.to_string();
    ensure!(
        !body.contains(PASSWORD)
            && !body.contains("otpauth://")
            && sentinels.iter().all(|sentinel| !body.contains(*sentinel)),
        "denial must not reflect credential material"
    );
    Ok(())
}
