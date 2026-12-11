//! STORY-006 signup branches: real IAM TLS/Postgres, simulated connector.
use crate::{
    assert_bound_account,
    browser_session_client::{
        check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    browser_tls, fixture_cleanup,
    fixtures::idp_connect::{resources, IdpConnectFixtures},
    fixtures::DbFixtures,
};
use anyhow::{ensure, Context as _};
use reqwest::{header, Method, StatusCode};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

const EMAIL: &str = "browser-github-signup@example.invalid";
const SUBJECT: &str = "987654321";
const SUGGESTION: &str = "githubsuggestion";
const CHOSEN: &str = "chosengithubsignup";

async fn business_snapshot(db: &DatabaseConnection) -> anyhow::Result<String> {
    // Exclude pending browser/OAuth protocol records. Never print the snapshot:
    // existing business rows can contain fixture credential values.
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT jsonb_build_object(
             'users',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM users t),
             'emails',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM user_emails t),
             'providers',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM provider_tokens t),
             'identities',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM identities t),
             'refresh',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM refresh_tokens t),
             'sessions',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.reference_hash),'[]'::jsonb)
                         FROM iam_browser_states t WHERE kind='session'),
             'admission',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.reference_hash),'[]'::jsonb)
                          FROM iam_browser_session_admission t)
             )::text AS snapshot"
                .to_owned(),
        ))
        .await?
        .context("missing signup business snapshot")?;
    Ok(row.try_get("", "snapshot")?)
}

async fn assert_pending_without_business_writes(
    browser: &BrowserSession,
    db: &DatabaseConnection,
    before: &str,
) -> anyhow::Result<()> {
    ensure!(
        !browser.has_session(),
        "provider preparation must not establish an authenticated cookie"
    );
    ensure!(
        business_snapshot(db).await? == before,
        "signup before explicit confirmation must leave business rows unchanged"
    );
    let denied = browser.request(Method::GET, "account").send().await?;
    error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
    Ok(())
}

async fn start_signup(browser: &mut BrowserSession, base: &str) -> anyhow::Result<String> {
    let response = browser
        .signed(Method::POST, "github/signup/start")
        .await?
        .json(&json!({}))
        .send()
        .await?;
    check_status(&response, StatusCode::OK, "GitHub browser signup START")?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    let body = safe_json(response).await?;
    ensure!(
        body.as_object().is_some_and(|object| object.len() == 1),
        "signup START must expose only the provider authorization URL"
    );
    let authorization = url::Url::parse(
        body["authorization_url"]
            .as_str()
            .context("missing signup authorization URL")?,
    )?;
    ensure!(
        authorization.scheme() == "https",
        "signup provider authorization must use HTTPS"
    );
    let parameters: std::collections::BTreeMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    ensure!(
        parameters.get("redirect_uri") == Some(&format!("{base}/api/auth/github/signup-callback")),
        "signup must use the existing purpose-specific callback"
    );
    parameters
        .get("state")
        .cloned()
        .context("missing signup state")
}

async fn complete_preparation(browser: &mut BrowserSession) -> anyhow::Result<()> {
    complete_preparation_for(browser, Some(EMAIL), SUGGESTION).await
}

async fn complete_preparation_for(
    browser: &mut BrowserSession,
    email: Option<&str>,
    suggestion: &str,
) -> anyhow::Result<()> {
    let response = browser
        .signed(Method::POST, "github/signup/complete")
        .await?
        .json(&json!({}))
        .send()
        .await?;
    let status = response.status();
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    let body = safe_json(response).await?;
    let error = body["error"]["code"].as_str().filter(|code| {
        matches!(
            *code,
            "flow_unavailable"
                | "existing_account"
                | "provider_sign_in_required"
                | "provider_cancelled"
                | "provider_authentication_failed"
                | "authentication_unavailable"
        )
    });
    ensure!(
        status == StatusCode::OK,
        "GitHub browser signup COMPLETE returned {status}, protocol error: {error:?}"
    );
    ensure!(
        body["state"] == "signup_required"
            && body["username_suggestion"] == suggestion
            && body["email"] == json!(email)
            && body["email_required"] == email.is_none(),
        "COMPLETE must preserve the suggestion and distinguish supplied from missing provider email"
    );
    for field in [
        "access_token",
        "refresh_token",
        "preparation_token",
        "registration_token",
        "user",
    ] {
        ensure!(
            body.get(field).is_none(),
            "signup preparation must not expose {field}"
        );
    }
    Ok(())
}

async fn confirm_signup_after_rollback(
    browser: &mut BrowserSession,
    db: &DatabaseConnection,
    before: &str,
) -> anyhow::Result<Value> {
    let response = browser
        .signed(Method::POST, "github/signup/confirm")
        .await?
        .json(&json!({"username": CHOSEN}));
    db.execute_unprepared(
        "ALTER TABLE iam_browser_session_admission
         ADD CONSTRAINT test_signup_refuse_admission CHECK (false) NOT VALID",
    )
    .await?;
    let refused = response.send().await;
    db.execute_unprepared(
        "ALTER TABLE iam_browser_session_admission
         DROP CONSTRAINT test_signup_refuse_admission",
    )
    .await?;
    error(
        refused?,
        StatusCode::SERVICE_UNAVAILABLE,
        "authentication_unavailable",
    )
    .await?;
    assert_pending_without_business_writes(browser, db, before).await?;
    confirm_signup_with_email(browser, None).await
}

async fn confirm_signup_with_email(
    browser: &mut BrowserSession,
    manual_email: Option<&str>,
) -> anyhow::Result<Value> {
    let mut input = json!({"username": CHOSEN});
    if let Some(email) = manual_email {
        input["email"] = json!(email);
    }
    let response = browser
        .signed(Method::POST, "github/signup/confirm")
        .await?
        .json(&input)
        .send()
        .await?;
    check_status(&response, StatusCode::OK, "GitHub browser signup CONFIRM")?;
    no_store(&response)?;
    browser.remember_cookies(&response)?;
    ensure!(
        browser.has_session(),
        "CONFIRM must establish the first bound session"
    );
    let body = safe_json(response).await?;
    ensure!(
        body.as_object().is_some_and(|object| object.len() == 3)
            && body["state"] == "authenticated"
            && body["return_to"].is_string(),
        "CONFIRM must return only the existing safe authenticated response shape"
    );
    let user = &body["user"];
    ensure!(
        user.as_object().is_some_and(|object| object.len() == 4)
            && user["id"].is_string()
            && user["username"] == CHOSEN
            && user["email"] == manual_email.unwrap_or(EMAIL)
            && (user["avatar_url"].is_null() || user["avatar_url"].is_string()),
        "confirmation must use the person's chosen username, not auto-accept the provider suggestion"
    );
    Ok(user.clone())
}

async fn assert_first_signup_session(db: &DatabaseConnection, user: &Value) -> anyhow::Result<()> {
    assert_first_signup_session_for(db, user, EMAIL, true).await
}

async fn assert_first_signup_session_for(
    db: &DatabaseConnection,
    user: &Value,
    email: &str,
    verified: bool,
) -> anyhow::Result<()> {
    let owner = Uuid::parse_str(user["id"].as_str().context("missing new account ID")?)?;
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT u.username, e.is_primary, e.is_verified,
             (SELECT COUNT(*) FROM users WHERE username=$2) AS accounts,
             (SELECT COUNT(*) FROM user_emails WHERE user_id=u.id) AS emails,
             (SELECT COUNT(*) FROM provider_tokens WHERE user_id=u.id) AS links,
             (SELECT COUNT(*) FROM provider_tokens
              WHERE user_id=u.id AND provider='github' AND provider_user_id=$4) AS matching_links,
             (SELECT COUNT(*) FROM refresh_tokens WHERE user_id=u.id) AS refreshes,
             (SELECT COUNT(*) FROM iam_browser_states
              WHERE user_id=u.id AND kind='session') AS sessions,
             (SELECT COUNT(*) FROM iam_browser_session_admission
              WHERE user_id=u.id AND NOT terminated) AS admission
             FROM users u JOIN user_emails e ON e.user_id=u.id WHERE u.id=$1 AND e.email=$3",
            [owner.into(), CHOSEN.into(), email.into(), SUBJECT.into()],
        ))
        .await?
        .context("confirmed signup account and primary email must exist")?;
    ensure!(
        row.try_get::<String>("", "username")? == CHOSEN
            && row.try_get::<bool>("", "is_primary")?
            && row.try_get::<bool>("", "is_verified")? == verified,
        "signup must persist the chosen username, exact primary address and intended verification state"
    );
    for field in [
        "accounts",
        "emails",
        "links",
        "matching_links",
        "sessions",
        "admission",
    ] {
        ensure!(
            row.try_get::<i64>("", field)? == 1,
            "confirmed signup must persist exactly one {field} row"
        );
    }
    ensure!(
        row.try_get::<i64>("", "refreshes")? == 0,
        "browser signup must not issue legacy platform refresh credentials"
    );
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn s006_e1_e8_github_signup_confirms_chosen_username_and_first_bound_session(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let mut profile = resources::github_arthur();
            profile.id = SUBJECT.to_owned();
            profile.username = SUGGESTION.to_owned();
            profile.email = Some(EMAIL.to_owned());
            profile.email_verified = true;
            idp.mock_complete_success("github", resources::success_tokens(), profile).await;
            let before = business_snapshot(&db).await?;
            let mut browser = BrowserSession::new(client, &base)?;
            let state = start_signup(&mut browser, &base).await?;
            assert_pending_without_business_writes(&browser, &db, &before).await?;
            let callback = browser
                .github_signup_callback(&[("state", &state), ("code", "fixture-signup-code")])?
                .send()
                .await?;
            check_status(&callback, StatusCode::SEE_OTHER, "GitHub signup callback")?;
            no_store(&callback)?;
            no_authenticated_cookie(&callback)?;
            ensure!(
                callback.headers().get(header::LOCATION)
                    .is_some_and(|location| location == "/signup/complete"),
                "callback must use the exact signup completion shell without URL credentials"
            );
            browser.remember_cookies(&callback)?;
            assert_pending_without_business_writes(&browser, &db, &before).await?;
            complete_preparation(&mut browser).await?;
            assert_pending_without_business_writes(&browser, &db, &before).await?;
            let user = confirm_signup_after_rollback(&mut browser, &db, &before).await?;
            assert_first_signup_session(&db, &user).await?;
            assert_bound_account(&mut browser, &user, true).await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "signup must exchange once in callback and never authenticate with the provider again"
            );
            Ok(())
        }),
    )
    .await
}

async fn signup_callback_without_business_writes(
    browser: &mut BrowserSession,
    base: &str,
    db: &DatabaseConnection,
    before: &str,
) -> anyhow::Result<()> {
    let state = start_signup(browser, base).await?;
    assert_pending_without_business_writes(browser, db, before).await?;
    let callback = browser
        .github_signup_callback(&[("state", &state), ("code", "fixture-signup-code")])?
        .send()
        .await?;
    check_status(&callback, StatusCode::SEE_OTHER, "GitHub signup callback")?;
    no_store(&callback)?;
    no_authenticated_cookie(&callback)?;
    ensure!(
        callback
            .headers()
            .get(header::LOCATION)
            .is_some_and(|location| location == "/signup/complete"),
        "callback must use the exact signup completion shell without URL credentials"
    );
    browser.remember_cookies(&callback)?;
    assert_pending_without_business_writes(browser, db, before).await
}

#[tokio::test]
#[serial_test::serial]
async fn s006_e6_missing_provider_email_saves_manual_primary_unverified_with_first_bound_session(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let manual_email = "manual+browser-signup@example.invalid";
            let db = fixture.db();
            DbFixtures::create_user_with_email_password(
                &db,
                "existing-username@example.invalid",
                crate::PASSWORD,
                Some("chosentaken"),
            )
            .await?;
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let mut profile = resources::github_arthur();
            profile.id = SUBJECT.to_owned();
            profile.username = SUGGESTION.to_owned();
            profile.email = None;
            // A provider flag cannot attest an address it did not supply.
            profile.email_verified = true;
            idp.mock_complete_success("github", resources::success_tokens(), profile)
                .await;
            let before = business_snapshot(&db).await?;
            let mut browser = BrowserSession::new(client, &base)?;
            signup_callback_without_business_writes(&mut browser, &base, &db, &before).await?;
            complete_preparation_for(&mut browser, None, SUGGESTION).await?;
            for input in [
                json!({"username": CHOSEN}),
                json!({"username": CHOSEN, "email": "not-an-email"}),
                json!({"username": "not a username", "email": manual_email}),
                json!({"username": "chosentaken", "email": manual_email}),
            ] {
                let response = browser
                    .signed(Method::POST, "github/signup/confirm")
                    .await?
                    .json(&input)
                    .send()
                    .await?;
                error(response, StatusCode::BAD_REQUEST, "invalid_request").await?;
                assert_pending_without_business_writes(&browser, &db, &before).await?;
            }
            let user = confirm_signup_with_email(&mut browser, Some(manual_email)).await?;
            assert_first_signup_session_for(&db, &user, manual_email, false).await?;
            assert_bound_account(&mut browser, &user, true).await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "manual email signup must not require another provider authentication"
            );
            Ok(())
        }),
    )
    .await
}

async fn assert_signup_conflict_without_business_writes(linked: bool) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let occupied_email = "existing-browser-github@example.invalid";
            let owner = DbFixtures::create_user_with_email_password(
                &db,
                occupied_email,
                "BrowserExisting-Password1a!",
                Some("existinggithubowner"),
            )
            .await?;
            if linked {
                DbFixtures::provider_token()
                    .arthur_github(owner.id())
                    .provider_user_id(SUBJECT.to_owned())
                    .commit(db.clone())
                    .await?;
            }
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let mut profile = resources::github_arthur();
            SUBJECT.clone_into(&mut profile.id);
            SUGGESTION.clone_into(&mut profile.username);
            // Isolate E4 identity conflict from E3's occupied-email condition.
            profile.email = Some(if linked { EMAIL } else { occupied_email }.to_owned());
            profile.email_verified = true;
            idp.mock_complete_success("github", resources::success_tokens(), profile)
                .await;
            let before = business_snapshot(&db).await?;
            let mut browser = BrowserSession::new(client, &base)?;
            signup_callback_without_business_writes(&mut browser, &base, &db, &before).await?;
            let response = browser
                .signed(Method::POST, "github/signup/complete")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            browser.remember_cookies(&response)?;
            let expected = if linked {
                "provider_sign_in_required"
            } else {
                "existing_account"
            };
            // Strict safe envelope excludes user data, credentials and any
            // registration/preparation continuation, including nested fields.
            error(response, StatusCode::CONFLICT, expected).await?;
            assert_pending_without_business_writes(&browser, &db, &before).await?;
            ensure!(
                idp.endpoint_counts().await == [1, 1, 0, 0, 0],
                "signup guidance must follow one callback exchange without legacy fallback"
            );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn s006_e3_occupied_provider_email_returns_existing_account_without_business_writes(
) -> anyhow::Result<()> {
    assert_signup_conflict_without_business_writes(false).await
}

#[tokio::test]
#[serial_test::serial]
async fn s006_e4_linked_provider_identity_returns_sign_in_required_without_business_writes(
) -> anyhow::Result<()> {
    assert_signup_conflict_without_business_writes(true).await
}

#[tokio::test]
#[serial_test::serial]
async fn github_signup_callback_refusals_do_not_create_accounts_or_sessions() -> anyhow::Result<()>
{
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let before = business_snapshot(&db).await?;
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            idp.mock_complete_failure("github", 401).await;
            for (provider_parameter, provider_value, expected) in [
                ("error", "access_denied", "provider_cancelled"),
                ("error", "server_error", "provider_authentication_failed"),
                ("code", "", "provider_authentication_failed"),
                (
                    "code",
                    "fixture-rejected-code",
                    "provider_authentication_failed",
                ),
            ] {
                let mut browser = BrowserSession::new(client.clone(), &base)?;
                let state = start_signup(&mut browser, &base).await?;
                let callback = browser
                    .github_signup_callback(&[
                        ("state", &state),
                        (provider_parameter, provider_value),
                    ])?
                    .send()
                    .await?;
                check_status(
                    &callback,
                    StatusCode::SEE_OTHER,
                    "GitHub signup refusal callback",
                )?;
                no_store(&callback)?;
                no_authenticated_cookie(&callback)?;
                ensure!(
                    callback
                        .headers()
                        .get(header::LOCATION)
                        .is_some_and(|location| location == "/signup/complete"),
                    "the callback must convey the refusal through a bound COMPLETE request"
                );
                browser.remember_cookies(&callback)?;
                let complete = browser
                    .signed(Method::POST, "github/signup/complete")
                    .await?
                    .json(&json!({}))
                    .send()
                    .await?;
                error(complete, StatusCode::BAD_REQUEST, expected).await?;
                assert_pending_without_business_writes(&browser, &db, &before).await?;
            }
            ensure!(
                idp.endpoint_counts().await == [4, 1, 0, 0, 0],
                "only a callback with a code may attempt an exchange"
            );
            Ok(())
        }),
    )
    .await
}
