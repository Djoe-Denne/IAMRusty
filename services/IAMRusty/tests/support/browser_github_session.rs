//! Real IAM TLS/Postgres; only the outbound GitHub connector is simulated.

use super::{
    assert_bound_account,
    browser_session_client::{
        check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    browser_tls, enroll_local_factor, fixture_cleanup, fixtures, totp_app_oracle, PASSWORD,
};
use anyhow::{ensure, Context as _};
use fixtures::idp_connect::{resources, IdpConnectFixtures};
use iam_domain::port::repository::IdentityRepository as _;
use iam_infra::repository::SeaOrmIdentityRepository;
use reqwest::{header, Method, Response, StatusCode};
use serde_json::json;

async fn start(browser: &mut BrowserSession, return_to: &str) -> anyhow::Result<String> {
    let response = browser
        .signed(Method::POST, "github/start")
        .await?
        .json(&json!({"return_to": return_to}))
        .send()
        .await?;
    check_status(&response, StatusCode::OK, "GitHub browser START")?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    let body = safe_json(response).await?;
    let location = body["authorization_url"]
        .as_str()
        .context("missing provider URL")?;
    let parsed = url::Url::parse(location)?;
    ensure!(
        parsed.scheme() == "https",
        "GitHub authorization must use HTTPS"
    );
    parsed
        .query_pairs()
        .find_map(|(name, value)| (name == "state").then(|| value.into_owned()))
        .context("missing provider state")
}

fn pending_callback(response: &Response) -> anyhow::Result<()> {
    check_status(response, StatusCode::SEE_OTHER, "GitHub bound callback")?;
    no_store(response)?;
    no_authenticated_cookie(response)?;
    ensure!(
        response
            .headers()
            .get(header::LOCATION)
            .is_some_and(|value| value == "/login/complete"),
        "callback must use the exact completion shell without credentials"
    );
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn b05_linked_github_without_provider_email_reads_real_account() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = fixtures::DbFixtures::user()
                .arthur()
                .commit(db.clone())
                .await?;
            SeaOrmIdentityRepository::new(db.clone())
                .ensure_platform_identity(owner.id(), &base)
                .await?;
            let mut profile = resources::github_arthur();
            profile.email = None;
            fixtures::DbFixtures::provider_token()
                .arthur_github(owner.id())
                .provider_user_id(profile.id.clone())
                .commit(db.clone())
                .await?;
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_success("github", resources::success_tokens(), profile)
                .await;

            let mut browser = BrowserSession::new(client, &base)?;
            let project = "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc";
            let state = start(&mut browser, project).await?;
            let callback = browser
                .github_callback(&[("state", &state), ("code", "fixture-code")])?
                .send()
                .await?;
            pending_callback(&callback)?;
            ensure!(
                !browser.has_session(),
                "B05 callback alone must not issue a session"
            );
            let response = complete_once(&mut browser).await?;
            check_status(&response, StatusCode::OK, "B05 bound GitHub completion")?;
            no_store(&response)?;
            browser.remember_cookies(&response)?;
            ensure!(
                browser.has_session(),
                "B05 continuation must issue the bound session"
            );
            let result = safe_json(response).await?;
            let user = &result["user"];
            ensure!(
                user["id"] == owner.id().to_string()
                    && user["email"] == serde_json::Value::Null
                    && result["return_to"] == project
                    && result.get("access_token").is_none()
                    && result.get("refresh_token").is_none(),
                "B05 must return the exact linked owner and no credentials"
            );
            assert_bound_account(&mut browser, user, true).await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "B05 exchanges only in callback"
            );
            Ok(())
        }),
    )
    .await
}

async fn complete_once(browser: &mut BrowserSession) -> anyhow::Result<Response> {
    let first = browser
        .signed(Method::POST, "complete")
        .await?
        .json(&json!({}));
    let second = browser
        .signed(Method::POST, "complete")
        .await?
        .json(&json!({}));
    let (first, second) = tokio::try_join!(first.send(), second.send())?;
    let (success, refused) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    error(refused, StatusCode::CONFLICT, "flow_unavailable").await?;
    Ok(success)
}

#[tokio::test]
#[serial_test::serial]
async fn b06_github_cancellation_never_admits_or_exchanges() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let mut browser = BrowserSession::new(client, &base)?;
            let state = start(&mut browser, "/status").await?;
            let callback = browser
                .github_callback(&[("state", &state), ("error", "access_denied")])?
                .send()
                .await?;
            pending_callback(&callback)?;
            let refusal = browser
                .signed(Method::POST, "complete")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            error(refusal, StatusCode::BAD_REQUEST, "provider_cancelled").await?;
            let account = browser.request(Method::GET, "account").send().await?;
            error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            ensure!(
                idp.endpoint_counts().await == [1, 0, 0, 0, 0],
                "B06 cancellation must not exchange a code"
            );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b05_unlinked_github_does_not_sign_in_by_matching_email() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "unlinked-github-browser@example.invalid";
            fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("notlinked"),
            )
            .await?;
            let mut profile = resources::github_arthur();
            profile.email = Some(email.to_owned());
            profile.email_verified = true;
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_success("github", resources::success_tokens(), profile)
                .await;

            let mut browser = BrowserSession::new(client, &base)?;
            let state = start(&mut browser, "/status").await?;
            let callback = browser
                .github_callback(&[("state", &state), ("code", "fixture-code")])?
                .send()
                .await?;
            pending_callback(&callback)?;
            let refused = browser
                .signed(Method::POST, "complete")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            let denial = error(
                refused,
                StatusCode::BAD_REQUEST,
                "provider_authentication_failed",
            )
            .await?;
            ensure!(
                denial.get("registration_token").is_none() && !browser.has_session(),
                "B05 an unlinked provider must not authenticate or offer account creation"
            );
            let denied = browser.request(Method::GET, "account").send().await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "B05 refusal follows one provider completion"
            );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b07_linked_github_requires_enrolled_local_totp() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "github-with-local-factor@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("githubfactor"),
            )
            .await?;
            let profile = resources::github_arthur();
            fixtures::DbFixtures::provider_token()
                .arthur_github(owner.id())
                .provider_user_id(profile.id.clone())
                .commit(db.clone())
                .await?;
            let (seed, activation_step) = enroll_local_factor(&client, &base, email).await?;
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_success("github", resources::success_tokens(), profile)
                .await;

            let mut browser = BrowserSession::new(client, &base)?;
            let state = start(&mut browser, "/status").await?;
            let callback = browser
                .github_callback(&[("state", &state), ("code", "fixture-code")])?
                .send()
                .await?;
            pending_callback(&callback)?;
            let response = browser
                .signed(Method::POST, "complete")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(
                &response,
                StatusCode::ACCEPTED,
                "B07 require an IAM authenticator code",
            )?;
            no_store(&response)?;
            no_authenticated_cookie(&response)?;
            browser.remember_cookies(&response)?;
            ensure!(
                safe_json(response).await? == json!({"state": "mfa_required", "method": "totp"}),
                "B07 does not grant authority before verifying the local factor"
            );
            let denied = browser.request(Method::GET, "account").send().await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;

            let step = totp_app_oracle::usable_step(Some(activation_step)).await?;
            let response = browser
                .signed(Method::POST, "mfa")
                .await?
                .json(&json!({"code":totp_app_oracle::code(&seed, step)}))
                .send()
                .await?;
            check_status(&response, StatusCode::OK, "B07 complete local MFA")?;
            browser.remember_cookies(&response)?;
            let body = safe_json(response).await?;
            ensure!(
                body["user"]["id"] == owner.id().to_string(),
                "B07 retains the bound account"
            );
            assert_bound_account(&mut browser, &body["user"], true).await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "B07 never re-exchanges the OAuth code"
            );
            Ok(())
        }),
    )
    .await
}
