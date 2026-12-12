//! Real IAM TLS/Postgres; only the outbound GitHub connector is simulated.

use super::{
    assert_bound_account,
    browser_session_client::{
        check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    browser_tls, common, enroll_local_factor, fixture_cleanup, fixtures, totp_app_oracle, PASSWORD,
};
use anyhow::{ensure, Context as _};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use fixtures::idp_connect::{resources, IdpConnectFixtures};
use iam_domain::{
    entity::oauth_transaction::hash_oauth_bytes, port::repository::IdentityRepository as _,
};
use iam_infra::repository::SeaOrmIdentityRepository;
use idp_connect_contract::dto::{AUTHORIZE_AUTHENTICATION_PATH, COMPLETE_AUTHORIZATION_PATH};
use reqwest::{header, Method, Response, StatusCode};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::sync::Arc;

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
async fn github_callback_binding_and_pkce_keep_two_independent_browser_transactions(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        |config| {
            config
                .idp
                .connectors
                .iter_mut()
                .find(|connector| connector.id == "github")
                .expect("fixture GitHub connector")
                .pkce_supported = true;
        },
        std::convert::identity,
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_failure("github", 400).await;

            let mut first = BrowserSession::new(client.clone(), &base)?;
            let mut second = BrowserSession::new(client.clone(), &base)?;
            let one = start(&mut first, "/status").await?;
            let two = start(&mut second, "/status").await?;
            ensure!(one != two, "each authorization must use independent state");
            let query = [("state", one.as_str()), ("code", "fixture-code")];

            let absent_cookie = client
                .get(format!("{base}/api/auth/github/callback"))
                .query(&query);
            let wrong_cookie = second.github_callback(&query)?;
            let wrong_intent = first.github_signup_callback(&query)?;
            let good_callback = first.github_callback(&query)?;
            let mut wrong_provider = first.github_callback(&query)?.build()?;
            wrong_provider
                .url_mut()
                .set_path("/iam/api/auth/gitlab/callback");
            let mut duplicate_cookie = first.github_callback(&query)?.build()?;
            let cookie = duplicate_cookie.headers()[header::COOKIE].clone();
            duplicate_cookie
                .headers_mut()
                .append(header::COOKIE, cookie);
            for response in [
                absent_cookie.send().await?,
                wrong_cookie.send().await?,
                wrong_intent.send().await?,
                client.execute(duplicate_cookie).await?,
            ] {
                assert_invalid_state(response).await?;
            }
            let refused = client.execute(wrong_provider).await?;
            check_status(
                &refused,
                StatusCode::UNPROCESSABLE_ENTITY,
                "provider without a browser callback",
            )?;
            no_authenticated_cookie(&refused)?;
            assert_eq!(
                safe_json(refused).await?["error"]["error_code"],
                "connector_not_configured"
            );
            ensure!(
                idp.endpoint_counts().await == [2, 0, 0, 0, 0],
                "invalid bindings must not call complete"
            );

            let replay = good_callback
                .try_clone()
                .context("repeatable callback request")?;
            let (a, b) = tokio::try_join!(good_callback.send(), replay.send())?;
            let (accepted, denied) = if a.status() == StatusCode::SEE_OTHER {
                (a, b)
            } else {
                (b, a)
            };
            pending_callback(&accepted)?;
            assert_invalid_state(denied).await?;
            ensure!(
                idp.endpoint_counts().await == [2, 1, 0, 0, 0],
                "concurrent callbacks must exchange once"
            );
            let second_callback = second
                .github_callback(&[("state", &two), ("code", "fixture-code")])?
                .send()
                .await?;
            pending_callback(&second_callback)?;
            ensure!(
                idp.endpoint_counts().await == [2, 2, 0, 0, 0],
                "other browser still completes independently"
            );

            let requests = idp.received_requests().await;
            for state in [&one, &two] {
                let authorize = requests
                    .iter()
                    .filter(|request| request.url.path().ends_with(AUTHORIZE_AUTHENTICATION_PATH))
                    .filter_map(|request| {
                        serde_json::from_slice::<serde_json::Value>(&request.body).ok()
                    })
                    .find(|body| body["state"].as_str() == Some(state.as_str()))
                    .context("missing real V2 authorize call")?;
                let complete = requests
                    .iter()
                    .filter(|request| request.url.path().ends_with(COMPLETE_AUTHORIZATION_PATH))
                    .filter_map(|request| {
                        serde_json::from_slice::<serde_json::Value>(&request.body).ok()
                    })
                    .find(|body| body["expected_nonce"] == authorize["nonce"])
                    .context("complete must use the exact persisted authentication nonce")?;
                let verifier = complete["code_verifier"]
                    .as_str()
                    .context("missing PKCE verifier")?;
                let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                ensure!(authorize["code_challenge"].as_str() == Some(challenge.as_str()));
                ensure!(
                    authorize["code_challenge_method"] == "S256"
                        && authorize.get("code_verifier").is_none()
                );
                ensure!(authorize["redirect_uri"] == complete["redirect_uri"]);
            }
            let consumed = db
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "SELECT COUNT(*) AS n FROM oauth_transactions WHERE consumed_at IS NOT NULL
             AND authentication_nonce IS NULL AND pkce_verifier IS NULL",
                ))
                .await?
                .context("missing consumed count")?;
            assert_eq!(consumed.try_get::<i64>("", "n")?, 2);

            let mut expired_browser = BrowserSession::new(client, &base)?;
            let expired = start(&mut expired_browser, "/status").await?;
            let changed = db
                .execute_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "UPDATE oauth_transactions SET expires_at = NOW() - INTERVAL '1 second'
             WHERE consumed_at IS NULL",
                ))
                .await?;
            assert_eq!(changed.rows_affected(), 1);
            assert_invalid_state(
                expired_browser
                    .github_callback(&[("state", &expired), ("code", "fixture-code")])?
                    .send()
                    .await?,
            )
            .await?;
            ensure!(
                idp.endpoint_counts().await == [3, 2, 0, 0, 0],
                "expired callback must not call complete"
            );
            Ok(())
        }),
    )
    .await
}

async fn assert_invalid_state(response: Response) -> anyhow::Result<()> {
    check_status(
        &response,
        StatusCode::BAD_REQUEST,
        "OAuth transaction refusal",
    )?;
    no_authenticated_cookie(&response)?;
    let body = safe_json(response).await?;
    ensure!(body["error"]["error_code"] == "invalid_state");
    ensure!(body.get("access_token").is_none() && body.get("refresh_token").is_none());
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn github_start_refuses_connector_hmac_mismatch_without_redirect() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        |config| {
            config
                .idp
                .connectors
                .iter_mut()
                .find(|connector| connector.id == "github")
                .expect("fixture GitHub connector")
                .hmac_secret = "wrong-fixture-connector-hmac".into();
        },
        std::convert::identity,
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let mut browser = BrowserSession::new(client, &base)?;
            let response = browser
                .signed(Method::POST, "github/start")
                .await?
                .json(&json!({"return_to": "/status"}))
                .send()
                .await?;
            ensure!(response.headers().get(header::LOCATION).is_none());
            let body = error(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication_unavailable",
            )
            .await?;
            ensure!(body.get("authorization_url").is_none());
            ensure!(idp.endpoint_counts().await == [1, 0, 0, 0, 0]);
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn github_callback_writer_failure_preserves_transaction_until_retry() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_failure("github", 400).await;
            let mut browser = BrowserSession::new(client, &base)?;
            let state = start(&mut browser, "/status").await?;
            let lookup = Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT id, consumed_at IS NULL AS pending, authentication_nonce, pkce_verifier
             FROM oauth_transactions WHERE state_hash=$1",
                [hash_oauth_bytes(state.as_bytes()).to_vec().into()],
            );
            let before = db
                .query_one_raw(lookup.clone())
                .await?
                .context("missing OAuth BEGIN")?;
            let id: uuid::Uuid = before.try_get("", "id")?;
            let nonce: String = before.try_get("", "authentication_nonce")?;
            let verifier: Option<String> = before.try_get("", "pkce_verifier")?;
            let callback =
                browser.github_callback(&[("state", &state), ("code", "fixture-code")])?;
            let retry = callback
                .try_clone()
                .context("repeatable callback request")?;
            let name = format!("test_oauth_consume_{}", uuid::Uuid::new_v4().simple());
            db.execute_unprepared(&format!(
                "BEGIN; CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN IF OLD.id='{id}' THEN RAISE EXCEPTION 'fixture-only OAuth storage error';
             END IF; RETURN NEW; END $$;
             CREATE TRIGGER {name} BEFORE UPDATE ON oauth_transactions
             FOR EACH ROW EXECUTE FUNCTION {name}(); COMMIT;"
            ))
            .await?;
            let refused = callback.send().await;
            db.execute_unprepared(&format!(
                "DROP TRIGGER {name} ON oauth_transactions; DROP FUNCTION {name}()"
            ))
            .await?;
            let refused = refused?;
            check_status(
                &refused,
                StatusCode::SERVICE_UNAVAILABLE,
                "OAuth consume rollback",
            )?;
            no_authenticated_cookie(&refused)?;
            let body = refused.text().await?;
            ensure!(
                !body.contains("fixture-only") && !body.contains(&state) && !body.contains(&nonce)
            );
            let body: serde_json::Value = serde_json::from_str(&body)
                .map_err(|_| anyhow::anyhow!("expected generic OAuth error JSON"))?;
            ensure!(body["error"]["error_code"] == "oauth_transaction_unavailable");
            ensure!(idp.endpoint_counts().await == [1, 0, 0, 0, 0]);
            let row = db
                .query_one_raw(lookup)
                .await?
                .context("OAuth transaction must survive rollback")?;
            ensure!(row.try_get::<bool>("", "pending")?);
            ensure!(row.try_get::<String>("", "authentication_nonce")? == nonce);
            ensure!(row.try_get::<Option<String>>("", "pkce_verifier")? == verifier);
            pending_callback(&retry.send().await?)?;
            ensure!(idp.endpoint_counts().await == [1, 1, 0, 0, 0]);
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn github_exchange_failures_consume_once_without_business_writes() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let idp = IdpConnectFixtures::service().await;
        for status in [400, 401, 403, 429, 502] {
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_failure("github", status).await;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let state = start(&mut browser, "/status").await?;
            let callback = browser.github_callback(&[("state", &state), ("code", "fixture-code")])?;
            let replay = callback.try_clone().context("repeatable callback request")?;
            pending_callback(&callback.send().await?)?;
            let refused = browser.signed(Method::POST, "complete").await?.json(&json!({})).send().await?;
            error(refused, StatusCode::BAD_REQUEST, "provider_authentication_failed").await?;
            ensure!(!browser.has_session());
            assert_invalid_state(replay.send().await?).await?;
            ensure!(idp.endpoint_counts().await == [1, 1, 0, 0, 0], "failed exchanges must not retry or fall back");
        }
        let business = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT (SELECT COUNT(*) FROM users) + (SELECT COUNT(*) FROM user_emails) +
             (SELECT COUNT(*) FROM provider_tokens) + (SELECT COUNT(*) FROM iam_browser_session_admission) AS n",
        )).await?.context("missing OAuth business state count")?;
        assert_eq!(business.try_get::<i64>("", "n")?, 0);
        Ok(())
    })).await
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

            let mut browser = BrowserSession::new(client.clone(), &base)?;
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

            let other = fixtures::DbFixtures::user()
                .bob()
                .commit(db.clone())
                .await?;
            let other_email = fixtures::DbFixtures::user_email()
                .bob_primary(other.id())
                .with_verified(true)
                .commit(db.clone())
                .await?;
            let mut linked_profile = resources::github_arthur();
            linked_profile.email = Some(other_email.email().to_owned());
            linked_profile.email_verified = true;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_success("github", resources::success_tokens(), linked_profile)
                .await;
            let mut replayed_identity = BrowserSession::new(client.clone(), &base)?;
            let state = start(&mut replayed_identity, "/status").await?;
            let callback = replayed_identity
                .github_callback(&[("state", &state), ("code", "fixture-code")])?
                .send()
                .await?;
            pending_callback(&callback)?;
            let result = complete_once(&mut replayed_identity).await?;
            check_status(
                &result,
                StatusCode::OK,
                "linked identity with changed provider address",
            )?;
            replayed_identity.remember_cookies(&result)?;
            let result = safe_json(result).await?;
            assert_eq!(result["user"]["id"], owner.id().to_string());
            assert!(result["user"]["email"].is_null());

            for email in [
                other_email.email(),
                "unclaimed-provider-address@example.invalid",
            ] {
                let mut unlinked = resources::github_bob();
                unlinked.email = Some(email.to_owned());
                unlinked.email_verified = true;
                idp.reset().await;
                idp.mock_authorize_browser_github().await;
                idp.mock_complete_success("github", resources::success_tokens(), unlinked)
                    .await;
                let mut browser = BrowserSession::new(client.clone(), &base)?;
                let state = start(&mut browser, "/status").await?;
                pending_callback(
                    &browser
                        .github_callback(&[("state", &state), ("code", "fixture-code")])?
                        .send()
                        .await?,
                )?;
                let refused = browser
                    .signed(Method::POST, "complete")
                    .await?
                    .json(&json!({}))
                    .send()
                    .await?;
                error(
                    refused,
                    StatusCode::BAD_REQUEST,
                    "provider_authentication_failed",
                )
                .await?;
                ensure!(!browser.has_session());
            }
            let persisted = db
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "SELECT (SELECT COUNT(*) FROM users) AS users,
                        (SELECT COUNT(*) FROM user_emails) AS emails,
                        (SELECT COUNT(*) FROM provider_tokens) AS links,
                        (SELECT COUNT(*) FROM iam_browser_session_admission) AS sessions",
                ))
                .await?
                .context("missing OAuth account state")?;
            assert_eq!(persisted.try_get::<i64>("", "users")?, 2);
            assert_eq!(persisted.try_get::<i64>("", "emails")?, 1);
            assert_eq!(persisted.try_get::<i64>("", "links")?, 1);
            assert_eq!(persisted.try_get::<i64>("", "sessions")?, 2);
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

struct PendingGithub {
    browser: BrowserSession,
    owner: uuid::Uuid,
    seed: [u8; 20],
    activation_step: u64,
    backup: String,
    idp: fixtures::idp_connect::service::IdpConnectMockService,
}

async fn github_factor(
    db: Arc<sea_orm::DatabaseConnection>,
    base: &str,
    client: reqwest::Client,
) -> anyhow::Result<PendingGithub> {
    let email = "github-with-local-factor@example.invalid";
    let owner = fixtures::DbFixtures::create_user_with_email_password(
        &db,
        email,
        PASSWORD,
        Some("githubfactor"),
    )
    .await?;
    SeaOrmIdentityRepository::new(db.clone())
        .ensure_platform_identity(owner.id(), base)
        .await?;
    let profile = resources::github_arthur();
    fixtures::DbFixtures::provider_token()
        .arthur_github(owner.id())
        .provider_user_id(profile.id.clone())
        .commit(db.clone())
        .await?;
    let (seed, activation_step, backup) = enroll_local_factor(db, owner.model()).await?;
    let idp = IdpConnectFixtures::service().await;
    idp.reset().await;
    idp.mock_authorize_browser_github().await;
    idp.mock_complete_success("github", resources::success_tokens(), profile)
        .await;

    let mut browser = BrowserSession::new(client, base)?;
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
    Ok(PendingGithub {
        browser,
        owner: owner.id(),
        seed,
        activation_step,
        backup,
        idp,
    })
}

#[tokio::test]
#[serial_test::serial]
async fn b07_linked_github_requires_enrolled_local_totp() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let PendingGithub {
                mut browser,
                owner,
                seed,
                activation_step,
                idp,
                ..
            } = Box::pin(github_factor(fixture.db(), &base, client)).await?;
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
                body["user"]["id"] == owner.to_string(),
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

async fn recover_after_provider(browser: &mut BrowserSession, backup: &str) -> anyhow::Result<()> {
    let start = browser
        .signed(Method::POST, "mfa")
        .await?
        .json(&json!({"action":"recover","recovery_code":backup}))
        .send()
        .await?;
    check_status(&start, StatusCode::CREATED, "provider recovery setup")?;
    no_authenticated_cookie(&start)?;
    let setup = safe_json(start).await?;
    let seed =
        totp_app_oracle::seed_from_uri(setup["otpauth_uri"].as_str().context("missing setup")?)?;
    let step = totp_app_oracle::usable_step(None).await?;
    let result = browser
        .signed(Method::POST, "mfa")
        .await?
        .json(
            &json!({"action":"confirm","enrollment_id":setup["enrollment_id"],
                     "code":totp_app_oracle::code(&seed,step)}),
        )
        .send()
        .await?;
    check_status(&result, StatusCode::OK, "provider recovery confirmation")?;
    no_authenticated_cookie(&result)?;
    no_store(&result)?;
    ensure!(safe_json(result).await?["recovery_code"]
        .as_str()
        .is_some_and(|s| s.len() == 43 && s != backup));
    Ok(())
}

async fn provider_recovery_recipient(profile_proof: bool) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let PendingGithub { mut browser, owner, backup, idp, .. } =
            Box::pin(github_factor(db.clone(), &base, client)).await?;
        // The linked provider remains available when the primary is not verified.
        db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "UPDATE user_emails SET is_verified=false WHERE user_id=$1", [owner.into()])).await?;
        let target = "profile-proven@example.invalid";
        fixtures::DbFixtures::user_email().user_id(owner).email(target)
            .id(uuid::Uuid::from_u128(1)).with_primary(false).with_verified(false)
            .commit(db.clone()).await?;
        if profile_proof {
            db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "INSERT INTO profile_email_verifications
                 (address_id,user_id,email,token_digest,issued_at,expires_at,confirmed_at)
                 SELECT id,user_id,email,$3,now(),now()+interval '1 day',now()
                 FROM user_emails WHERE user_id=$1 AND email=$2",
                [owner.into(),target.into(),vec![1_u8;32].into()])).await?;
            fixtures::DbFixtures::user_email().user_id(owner).email("verified-alias@example.invalid")
                .id(uuid::Uuid::from_u128(2)).with_primary(false).with_verified(true)
                .commit(db.clone()).await?;
        }
        Box::pin(recover_after_provider(&mut browser, &backup)).await?;
        let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "SELECT count(*) AS notices, count(*) FILTER (WHERE payload_json->>'email'=$2) AS intended,
             (SELECT count(*) FROM iam_browser_states WHERE user_id=$1 AND kind='session') AS sessions
             FROM rustycog_outbox_events WHERE aggregate_id=$1 AND event_type='authenticator_changed'",
            [owner.into(),target.into()])).await?.context("provider recovery state")?;
        assert_eq!(row.try_get::<i64>("","notices")?, i64::from(profile_proof));
        assert_eq!(row.try_get::<i64>("","intended")?, i64::from(profile_proof));
        assert_eq!(row.try_get::<i64>("","sessions")?, 0);
        ensure!(idp.endpoint_counts().await == [1,1,0,0,0]);
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn provider_recovery_notifies_the_first_verified_secondary() -> anyhow::Result<()> {
    Box::pin(provider_recovery_recipient(true)).await
}

#[tokio::test]
#[serial_test::serial]
async fn provider_recovery_without_verified_recipient_creates_no_mail() -> anyhow::Result<()> {
    Box::pin(provider_recovery_recipient(false)).await
}
