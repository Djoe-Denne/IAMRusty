//! STORY-001 v2 E2/E3: browser registration is not authenticated finalization.
use crate::{
    browser_session_client::{
        check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    browser_tls, common, fixture_cleanup,
    fixtures::DbFixtures,
};
use anyhow::{ensure, Context as _};
use reqwest::{Method, StatusCode};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::json;

async fn assert_registration_state(
    fixture: &common::TestFixture,
    email: &str,
    username: Option<&str>,
) -> anyhow::Result<uuid::Uuid> {
    let row = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT u.id, u.username, e.is_primary, e.is_verified, \
             (SELECT COUNT(*) FROM refresh_tokens WHERE user_id=u.id) AS refreshes, \
             (SELECT COUNT(*) FROM iam_browser_states \
              WHERE user_id=u.id AND kind='session') AS sessions, \
             (SELECT COUNT(*) FROM user_email_verification WHERE email=e.email) AS verifications, \
             (SELECT COUNT(*) FROM user_emails WHERE email=e.email) AS email_owners, \
             (SELECT COUNT(*) FROM rustycog_outbox_events \
              WHERE event_type='user_signed_up' AND aggregate_id=u.id) AS signups \
             FROM users u JOIN user_emails e ON e.user_id=u.id WHERE e.email=$1",
            [email.into()],
        ))
        .await?
        .context("browser signup must persist the intended account and email")?;
    let stored_username: Option<String> = row.try_get("", "username")?;
    ensure!(
        stored_username.as_deref() == username,
        "registration must persist the username only after explicit completion"
    );
    ensure!(
        row.try_get::<bool>("", "is_primary")? && !row.try_get::<bool>("", "is_verified")?,
        "registration must keep its primary email unverified"
    );
    ensure!(
        row.try_get::<i64>("", "refreshes")? == 0
            && row.try_get::<i64>("", "sessions")? == 0,
        "neither registration step may persist refresh credentials or an authenticated browser session"
    );
    ensure!(
        row.try_get::<i64>("", "verifications")? == 1,
        "registration prepares one verification record before requesting delivery"
    );
    ensure!(
        row.try_get::<i64>("", "email_owners")? == 1,
        "registration must retain a single owner for the address"
    );
    ensure!(
        row.try_get::<i64>("", "signups")? == i64::from(username.is_some()),
        "only username completion must commit a signup delivery intent, exactly once"
    );
    Ok(row.try_get("", "id")?)
}

async fn assert_pending_response(
    browser: &mut BrowserSession,
    response: reqwest::Response,
    expected: &str,
) -> anyhow::Result<()> {
    check_status(&response, StatusCode::ACCEPTED, expected)?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    ensure!(!browser.has_session(), "registration must not authenticate");
    let body = safe_json(response).await?;
    ensure!(
        body["state"] == expected,
        "registration must return {expected}"
    );
    for field in [
        "access_token",
        "refresh_token",
        "registration_token",
        "user",
    ] {
        ensure!(
            body.get(field).is_none(),
            "browser registration must not expose {field}"
        );
    }
    Ok(())
}

async fn signup_digest(
    db: &sea_orm::DatabaseConnection,
    user: uuid::Uuid,
    email: &str,
) -> anyhow::Result<String> {
    let record = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT v.token_digest FROM user_email_verification v
          JOIN user_emails e ON e.id=v.address_id AND e.user_id=v.user_id
           AND e.email=v.email WHERE e.user_id=$1 AND e.email=$2 AND v.consumed_at IS NULL",
            [user.into(), email.into()],
        ))
        .await?
        .context("address-bound registration verification")?;
    let digest: String = record.try_get("", "token_digest")?;
    ensure!(digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()));
    Ok(digest)
}

async fn assert_signup_delivery(
    db: &sea_orm::DatabaseConnection,
    user: uuid::Uuid,
    email: &str,
    draft: &str,
) -> anyhow::Result<()> {
    let record = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT payload_json FROM rustycog_outbox_events
          WHERE event_type='user_signed_up' AND aggregate_id=$1 AND version=2",
            [user.into()],
        ))
        .await?
        .context("sealed registration delivery")?;
    let payload: serde_json::Value = record.try_get("", "payload_json")?;
    let proof = delivery_envelope::open_fixture(&payload, delivery_envelope::Purpose::SignUp)?;
    let digest = signup_digest(db, user, email).await?;
    ensure!(payload["data"]["email"] == email);
    ensure!(proof.as_str() != draft && digest != draft);
    ensure!(!payload.to_string().contains(proof.as_str()));
    ensure!(digest == iam_domain::entity::email_verification::EmailVerification::digest(&proof));
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn e2_email_signup_requires_username_then_verification_without_authentication(
) -> anyhow::Result<()> {
    let events = common::MockEventPublisher::new().as_arc();
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_with_events(
        events.clone(),
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-email-signup@example.invalid";
            let mut browser = BrowserSession::new(client, &base)?;
            let signup = browser
                .signed(Method::POST, "signup")
                .await?
                .json(&json!({"email": email, "password": "BrowserSignup-Password1a!"}))
                .send()
                .await?;
            assert_pending_response(&mut browser, signup, "username_required").await?;
            let owner = assert_registration_state(&fixture, email, None).await?;
            let draft = signup_digest(&fixture.db(), owner, email).await?;
            let complete = browser
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "browseremailsignup"}))
                .send()
                .await?;
            assert_pending_response(&mut browser, complete, "verification_required").await?;
            ensure!(
                assert_registration_state(&fixture, email, Some("browseremailsignup")).await?
                    == owner,
                "username completion must update the original account"
            );
            assert_signup_delivery(&fixture.db(), owner, email, &draft).await?;
            let account = browser.request(Method::GET, "account").send().await?;
            error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            ensure!(
                !events.has_user_logged_in_event(),
                "neither registration step may publish an authenticated login"
            );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn signup_retry_keeps_one_draft_account_and_only_one_completion() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "signup-draft-retry@example.invalid";
            let password = "OriginalSignupPassword1!";
            let mut first = BrowserSession::new(client.clone(), &base)?;
            let response = submit_signup(&mut first, email, password).await?;
            assert_pending_response(&mut first, response, "username_required").await?;
            let owner = assert_registration_state(&fixture, email, None).await?;

            let mut wrong = BrowserSession::new(client.clone(), &base)?;
            let wrong_password = "WrongSignupPassword2!";
            let denied = error(
                submit_signup(&mut wrong, email, wrong_password).await?,
                StatusCode::BAD_REQUEST,
                "invalid_request",
            )
            .await?;
            ensure!(!denied.to_string().contains(wrong_password));
            assert_eq!(
                assert_registration_state(&fixture, email, None).await?,
                owner
            );

            let mut second = BrowserSession::new(client, &base)?;
            let response = submit_signup(&mut second, email, password).await?;
            assert_pending_response(&mut second, response, "username_required").await?;
            assert_eq!(
                assert_registration_state(&fixture, email, None).await?,
                owner
            );

            let delayed = first
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "losingdraft"}));
            let won = second
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "retrieddraft"}))
                .send()
                .await?;
            assert_pending_response(&mut second, won, "verification_required").await?;
            error(
                delayed.send().await?,
                StatusCode::CONFLICT,
                "flow_unavailable",
            )
            .await?;
            assert_eq!(
            assert_registration_state(&fixture, email, Some("retrieddraft")).await?,
            owner,
            "retries must complete the original account with one delivery intent and no session",
        );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn signup_rejects_bad_addresses_and_cannot_attach_a_password_to_an_existing_account(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let existing = DbFixtures::user().arthur().commit(db.clone()).await?;
            let address = DbFixtures::user_email()
                .arthur_primary(existing.id())
                .commit(db.clone())
                .await?;
            let linked = DbFixtures::provider_token()
                .arthur_github(existing.id())
                .commit(db.clone())
                .await?;
            let password = "SignupValidationPassword1!";
            let before = signup_counts(&db).await?;
            for email in [
                address.email(),
                "",
                "no-domain",
                "@example.invalid",
                "no-host@",
                "space here@example.invalid",
                "two@@example.invalid",
            ] {
                let mut browser = BrowserSession::new(client.clone(), &base)?;
                let response = submit_signup(&mut browser, email, password).await?;
                error(response, StatusCode::BAD_REQUEST, "invalid_request").await?;
            }
            assert_eq!(
                signup_counts(&db).await?,
                before,
                "refused signup must not write business state"
            );
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT password_hash FROM users WHERE id=$1",
                    [existing.id().into()],
                ))
                .await?
                .context("existing account must survive")?;
            assert!(row
                .try_get::<Option<String>>("", "password_hash")?
                .is_none());
            assert!(linked.check(db.clone()).await?);
            for email in [
                "valid@example.invalid",
                "user.name@example.invalid",
                "user+tag@example.invalid",
                "UPPERCASE@EXAMPLE.INVALID",
                "  whitespace@example.invalid  ",
            ] {
                let mut browser = BrowserSession::new(client.clone(), &base)?;
                let response = submit_signup(&mut browser, email, password).await?;
                assert_pending_response(&mut browser, response, "username_required").await?;
            }
            assert_eq!(
                signup_counts(&db).await?,
                (before.0 + 5, before.1 + 5, before.2)
            );
            Ok(())
        }),
    )
    .await
}

async fn submit_signup(
    browser: &mut BrowserSession,
    email: &str,
    password: &str,
) -> anyhow::Result<reqwest::Response> {
    Ok(browser
        .signed(Method::POST, "signup")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?)
}

async fn signup_counts(db: &sea_orm::DatabaseConnection) -> anyhow::Result<(i64, i64, i64)> {
    let row = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT (SELECT COUNT(*) FROM users) AS users,
                (SELECT COUNT(*) FROM user_email_verification) AS verifications,
                (SELECT COUNT(*) FROM rustycog_outbox_events WHERE event_type='user_signed_up') AS signups",
    )).await?.context("missing signup state")?;
    Ok((
        row.try_get("", "users")?,
        row.try_get("", "verifications")?,
        row.try_get("", "signups")?,
    ))
}

async fn assert_username_conflict_is_retryable(
    fixture: &common::TestFixture,
    base: &str,
    client: reqwest::Client,
) -> anyhow::Result<()> {
    let occupied = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        "occupied-browser-signup@example.invalid",
        "OccupiedSignup-Password1a!",
        Some("occupiedsignup"),
    )
    .await?;
    let email = "retryable-browser-signup@example.invalid";
    let mut browser = BrowserSession::new(client, base)?;
    let signup = browser
        .signed(Method::POST, "signup")
        .await?
        .json(&json!({"email": email, "password": "RetrySignup-Password1a!"}))
        .send()
        .await?;
    assert_pending_response(&mut browser, signup, "username_required").await?;
    let owner = assert_registration_state(fixture, email, None).await?;
    let refusal = browser
        .signed(Method::POST, "signup/complete")
        .await?
        .json(&json!({"username": "occupiedsignup"}))
        .send()
        .await?;
    // Keep the original pending reference and signer. A conflict response is not
    // allowed to require starting signup again or accepting a new continuation.
    error(refusal, StatusCode::CONFLICT, "username_taken")
        .await
        .context(
            "C-1: occupied username must be correctable username_taken, not flow_unavailable",
        )?;
    ensure!(
        assert_registration_state(fixture, email, None).await? == owner,
        "username refusal must preserve the pending account and commit no registration outbox intent"
    );
    ensure!(
        !browser.has_session(),
        "username refusal must not authenticate"
    );
    // A fresh exact completion proof, on the same BrowserSession: no second
    // signup/bootstrap, no password sign-in and no replacement signing key.
    let retry = browser
        .signed(Method::POST, "signup/complete")
        .await?
        .json(&json!({"username": "retriedsignup"}))
        .send()
        .await?;
    assert_pending_response(&mut browser, retry, "verification_required")
        .await
        .context("C-1: a fresh valid username must succeed on the original pending continuation")?;
    ensure!(
        assert_registration_state(fixture, email, Some("retriedsignup")).await? == owner,
        "retry must complete the original account with exactly one registration outbox intent and no sessions"
    );
    let existing = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT username FROM users WHERE id=$1",
            [occupied.id().into()],
        ))
        .await?
        .context("the account owning the occupied username must remain intact")?;
    ensure!(
        existing.try_get::<String>("", "username")? == "occupiedsignup",
        "a registration retry must not change the existing username owner"
    );
    let account = browser.request(Method::GET, "account").send().await?;
    error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn c1_email_signup_username_taken_retries_same_continuation_without_sessions(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(assert_username_conflict_is_retryable(
            &fixture, &base, client,
        )),
    )
    .await
}

async fn assert_password_rejected_without_session(
    client: &reqwest::Client,
    base: &str,
    email: &str,
    password: &str,
    status: StatusCode,
    expected_code: &str,
) -> anyhow::Result<serde_json::Value> {
    // Independent sign-in attempts must not replace the signup continuation.
    let mut browser = BrowserSession::new(client.clone(), base)?;
    let response = browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?;
    check_status(&response, status, expected_code)?;
    browser.remember_cookies(&response)?;
    ensure!(
        !browser.has_session(),
        "a registration-related password refusal must not establish a session"
    );
    // The existing strict envelope oracle also excludes continuations,
    // account details and access/refresh credentials, including nested fields.
    let rejected = error(response, status, expected_code).await?;
    let account = browser.request(Method::GET, "account").send().await?;
    error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
    Ok(rejected)
}

async fn assert_no_authenticated_rows(
    fixture: &common::TestFixture,
    owner: uuid::Uuid,
) -> anyhow::Result<()> {
    let row = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT \
             (SELECT COUNT(*) FROM refresh_tokens WHERE user_id=$1) AS refreshes, \
             (SELECT COUNT(*) FROM iam_browser_states \
              WHERE user_id=$1 AND kind='session') AS sessions",
            [owner.into()],
        ))
        .await?
        .context("missing registration session-count witness")?;
    ensure!(
        row.try_get::<i64>("", "refreshes")? == 0 && row.try_get::<i64>("", "sessions")? == 0,
        "registration and refused sign-in must not persist refresh or browser-session rows"
    );
    Ok(())
}

async fn assert_pending_sign_in_refusals(
    client: &reqwest::Client,
    base: &str,
    email: &str,
    password: &str,
    expected_code: &str,
) -> anyhow::Result<()> {
    assert_password_rejected_without_session(
        client,
        base,
        email,
        password,
        StatusCode::CONFLICT,
        expected_code,
    )
    .await?;
    let wrong = assert_password_rejected_without_session(
        client,
        base,
        email,
        "BrowserWrong-Password1a!",
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
    )
    .await?;
    let unknown = assert_password_rejected_without_session(
        client,
        base,
        "browser-email-unknown@example.invalid",
        password,
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
    )
    .await?;
    ensure!(
        wrong == unknown,
        "wrong password and unknown address must retain identical safe refusals"
    );
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn e3_email_signup_password_reports_pending_stage_without_session_or_continuation(
) -> anyhow::Result<()> {
    let events = common::MockEventPublisher::new().as_arc();
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_with_events(
        events.clone(),
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-email-pending-login@example.invalid";
            let password = "BrowserPending-Password1a!";
            let mut signup_browser = BrowserSession::new(client.clone(), &base)?;
            let signup = signup_browser
                .signed(Method::POST, "signup")
                .await?
                .json(&json!({"email": email, "password": password}))
                .send()
                .await?;
            assert_pending_response(&mut signup_browser, signup, "username_required").await?;
            let owner = assert_registration_state(&fixture, email, None).await?;
            for completed in [false, true] {
                if completed {
                    let completion = signup_browser
                        .signed(Method::POST, "signup/complete")
                        .await?
                        .json(&json!({"username": "browserpendinglogin"}))
                        .send()
                        .await?;
                    assert_pending_response(
                        &mut signup_browser,
                        completion,
                        "verification_required",
                    )
                    .await?;
                }
                let expected_code = if completed {
                    "email_not_verified"
                } else {
                    "registration_incomplete"
                };
                assert_pending_sign_in_refusals(&client, &base, email, password, expected_code)
                    .await?;
                let username = completed.then_some("browserpendinglogin");
                ensure!(
                    assert_registration_state(&fixture, email, username).await? == owner,
                    "refused sign-in must preserve the original registration"
                );
                assert_no_authenticated_rows(&fixture, owner).await?;
            }
            ensure!(
                !events.has_user_logged_in_event(),
                "pending registration password attempts must never publish a login"
            );
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn e3_email_signup_verified_pending_primary_completion_still_requires_separate_sign_in(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-verified-pending@example.invalid";
            let mut browser = BrowserSession::new(client, &base)?;
            let signup = browser
                .signed(Method::POST, "signup")
                .await?
                .json(&json!({"email": email, "password": "BrowserVerified-Password1a!"}))
                .send()
                .await?;
            assert_pending_response(&mut browser, signup, "username_required").await?;
            let owner = assert_registration_state(&fixture, email, None).await?;
            // Fixture transition only: address confirmation can precede username.
            let verified = fixture
                .db()
                .execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "UPDATE user_emails SET is_verified=true \
                     WHERE user_id=$1 AND email=$2 AND is_primary",
                    [owner.into(), email.into()],
                ))
                .await?;
            ensure!(
                verified.rows_affected() == 1,
                "fixture must confirm exactly the pending account's primary email"
            );
            let completion = browser
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "browserverifiedpending"}))
                .send()
                .await?;
            assert_pending_response(&mut browser, completion, "verification_required").await?;
            let saved = fixture
                .db()
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT u.username, e.is_verified FROM users u \
                     JOIN user_emails e ON e.user_id=u.id \
                     WHERE u.id=$1 AND e.email=$2 AND e.is_primary",
                    [owner.into(), email.into()],
                ))
                .await?
                .context("verified pending account must survive username completion")?;
            ensure!(
                saved.try_get::<String>("", "username")? == "browserverifiedpending"
                    && saved.try_get::<bool>("", "is_verified")?,
                "completion must save the username without undoing prior email confirmation"
            );
            assert_no_authenticated_rows(&fixture, owner).await?;
            let account = browser.request(Method::GET, "account").send().await?;
            error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            Ok(())
        }),
    )
    .await
}
