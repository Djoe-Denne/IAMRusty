//! Browser renewal and password recovery serialize at the authoritative account.
#[path = "support/browser_gateway.rs"]
mod browser_gateway;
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
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use axum::body::to_bytes;
use browser_gateway::{AdmittedAccount, BrowserGateway, GATEWAY_SAN};
use browser_session_client::{
    check_status, error, no_authenticated_cookie, safe_json, BrowserSession,
};
use reqwest::{Method, Response, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

async fn sign_in(
    browser: &mut BrowserSession,
    email: &str,
    password: &str,
) -> anyhow::Result<Response> {
    Ok(browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?)
}

async fn recovery_state(
    db: &DatabaseConnection,
    account: Uuid,
) -> anyhow::Result<(i64, i64, String)> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT u.auth_epoch,
                    (SELECT COUNT(*) FROM iam_browser_session_admission
                     WHERE user_id = u.id AND auth_epoch = u.auth_epoch AND NOT terminated) AS sessions,
                    (SELECT COUNT(*) FROM password_reset_tokens WHERE user_id = u.id) AS resets
             FROM users u WHERE u.id = $1",
            [account.into()],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing browser recovery account"))?;
    Ok((
        row.try_get("", "sessions")?,
        row.try_get("", "resets")?,
        row.try_get("", "auth_epoch")?,
    ))
}

#[tokio::test]
#[serial]
async fn recovery_and_browser_renewal_serialize_without_a_surviving_old_session(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "causal-browser-reset@example.com";
            let old_password = "CausalOld1a!";
            let new_password = "CausalNew2b!";
            let user = fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                old_password,
                Some("causalbrowserreset"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = sign_in(&mut browser, email, old_password).await?;
            check_status(&login, StatusCode::OK, "password sign-in before recovery")?;
            browser.remember_cookies(&login)?;
            assert_eq!(recovery_state(&db, user.id()).await?, (1, 0, "0".into()));

            let reset = fixtures::DbFixtures::password_reset_token()
                .valid(user.id())
                .commit(db.clone())
                .await?;
            let recovery_request = client
                .post(format!("{base}/api/auth/password/reset-confirm"))
                .json(&json!({"token": reset.token(), "new_password": new_password}));
            let replay = recovery_request
                .try_clone()
                .expect("buffered recovery JSON");
            let renewal = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}));
            let unused_renewal = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}));
            let unused_account = browser.signed(Method::GET, "account").await?;

            let separate = writer_barrier::independent_writer(&db).await;
            let (held, holder) = writer_barrier::hold(&separate, "users", user.id()).await;
            let recovery = owned_task::spawn(async move { recovery_request.send().await });
            let renewal = owned_task::spawn(async move { renewal.send().await });
            writer_barrier::wait_for_blocked(&db, holder, 2).await;
            held.commit().await?;
            let recovery = recovery.await??;
            check_status(&recovery, StatusCode::OK, "password recovery commit")?;
            no_authenticated_cookie(&recovery)?;
            assert_eq!(
                safe_json(recovery).await?,
                json!({
                    "message": "Password has been successfully reset"
                })
            );
            let renewal = renewal.await??;
            assert!(
                matches!(
                    renewal.status(),
                    StatusCode::NO_CONTENT | StatusCode::UNAUTHORIZED
                ),
                "renewal must linearize before or after recovery"
            );
            assert_eq!(recovery_state(&db, user.id()).await?, (0, 0, "1".into()));
            error(
                unused_renewal.send().await?,
                StatusCode::UNAUTHORIZED,
                "session_unavailable",
            )
            .await?;
            assert!(
                !replay.send().await?.status().is_success(),
                "consumed recovery proof cannot replay"
            );
            error(
                unused_account.send().await?,
                StatusCode::UNAUTHORIZED,
                "session_unavailable",
            )
            .await?;

            let mut fresh_browser = BrowserSession::new(client, &base)?;
            let invalid = sign_in(&mut fresh_browser, email, old_password).await?;
            error(invalid, StatusCode::UNAUTHORIZED, "invalid_credentials").await?;
            let valid = sign_in(&mut fresh_browser, email, new_password).await?;
            check_status(&valid, StatusCode::OK, "new password after recovery")?;
            fresh_browser.remember_cookies(&valid)?;
            let account = fresh_browser
                .signed(Method::GET, "account")
                .await?
                .send()
                .await?;
            check_status(&account, StatusCode::OK, "fresh session after recovery")?;
            assert_eq!(safe_json(account).await?["id"], user.id().to_string());
            let renewal = fresh_browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(
                &renewal,
                StatusCode::NO_CONTENT,
                "new epoch session can renew",
            )?;
            assert_eq!(recovery_state(&db, user.id()).await?, (1, 0, "1".into()));
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial]
async fn signed_in_password_change_keeps_the_browser_session_and_requires_the_current_password(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        |config| config.auth.mesh.trusted_gateway_san = GATEWAY_SAN.into(),
        std::convert::identity,
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            const CHANGE: &str = "/api/auth/password/reset-authenticated";
            let db = fixture.db();
            let email = "browser-password-change@example.invalid";
            let original = "BrowserChangeOriginal1!";
            let changed = "BrowserChangeNewPassword2!";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                original,
                Some("browserchange"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = sign_in(&mut browser, email, original).await?;
            check_status(&login, StatusCode::OK, "password sign-in before change")?;
            browser.remember_cookies(&login)?;
            let response = browser.signed(Method::GET, "account").await?.send().await?;
            check_status(&response, StatusCode::OK, "account admitted over TLS")?;
            let account = AdmittedAccount::from_browser_read(&base, &safe_json(response).await?);
            assert_eq!(account.subject(), owner.id());
            let baseline = (1, 0, String::from("0"));
            assert_eq!(recovery_state(&db, owner.id()).await?, baseline);
            let gateway = BrowserGateway::for_listener(&base);

            let request = json!({"current_password": original, "new_password": changed});
            for credential in [None, Some("Bearer invalid-jwt-token")] {
                let mut denied = client.post(format!("{base}{CHANGE}")).json(&request);
                if let Some(credential) = credential {
                    denied = denied.header(reqwest::header::AUTHORIZATION, credential);
                }
                assert_eq!(denied.send().await?.status(), StatusCode::UNAUTHORIZED);
            }
            let denied = gateway
                .request(
                    Method::POST,
                    CHANGE,
                    Some(&account),
                    Some(json!({"current_password": "incorrect", "new_password": changed})),
                )
                .await;
            assert_eq!(denied.status(), StatusCode::BAD_REQUEST);
            let body: Value = serde_json::from_slice(&to_bytes(denied.into_body(), 4096).await?)?;
            assert_eq!(body["error"]["error_code"], "incorrect_current_password");
            assert_eq!(body["error"]["message"], "Current password is incorrect");
            for weak in ["", "123", "1234567"] {
                let denied = gateway
                    .request(
                        Method::POST,
                        CHANGE,
                        Some(&account),
                        Some(json!({"current_password": original, "new_password": weak})),
                    )
                    .await;
                assert_eq!(denied.status(), StatusCode::UNPROCESSABLE_ENTITY);
            }
            assert_eq!(recovery_state(&db, owner.id()).await?, baseline);
            let mut signed_out = BrowserSession::new(client.clone(), &base)?;
            error(
                sign_in(&mut signed_out, email, changed).await?,
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
            )
            .await?;

            let response = gateway
                .request(Method::POST, CHANGE, Some(&account), Some(request))
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(!response.headers().contains_key(reqwest::header::SET_COOKIE));
            let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
            assert_eq!(
                body,
                json!({"message": "Password has been successfully changed"})
            );
            assert_eq!(recovery_state(&db, owner.id()).await?, baseline);
            let intents = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT COUNT(*) AS n FROM rustycog_outbox_events
             WHERE event_type = 'password_reset_requested' AND aggregate_id = $1",
                    [owner.id().into()],
                ))
                .await?
                .expect("reset intent count");
            assert_eq!(intents.try_get::<i64>("", "n")?, 0);

            let response = browser.signed(Method::GET, "account").await?.send().await?;
            check_status(
                &response,
                StatusCode::OK,
                "account remains admitted after signed-in change",
            )?;
            error(
                sign_in(&mut signed_out, email, original).await?,
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
            )
            .await?;
            let response = sign_in(&mut signed_out, email, changed).await?;
            check_status(
                &response,
                StatusCode::OK,
                "new password after signed-in change",
            )?;
            signed_out.remember_cookies(&response)?;
            assert_eq!(recovery_state(&db, owner.id()).await?, (2, 0, "0".into()));

            let requested = client
                .post(format!("{base}/api/auth/password/reset-request"))
                .json(&json!({"email": email}))
                .send()
                .await?;
            check_status(&requested, StatusCode::OK, "anonymous recovery request")?;
            let renewal = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(
                &renewal,
                StatusCode::NO_CONTENT,
                "a request alone cannot revoke the browser session",
            )?;
            assert_eq!(recovery_state(&db, owner.id()).await?, (2, 1, "0".into()));
            Ok(())
        }),
    )
    .await
}
