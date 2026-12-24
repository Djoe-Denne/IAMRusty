//! ADR-0415 browser session checks on direct IAM TLS/PostgreSQL.
//! `GitHub` is simulated at the connector boundary. Envoy and browser `WebCrypto` are separate.
#[path = "support/browser_account_idle.rs"]
mod browser_account_idle;
#[path = "support/browser_admission_projection.rs"]
mod browser_admission_projection;
#[path = "support/browser_email_signup.rs"]
mod browser_email_signup;
#[path = "support/browser_github_session.rs"]
mod browser_github_session;
#[path = "support/browser_github_signup.rs"]
mod browser_github_signup;
#[path = "support/browser_link_callback.rs"]
mod browser_link_callback;
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "support/totp_app_oracle.rs"]
mod totp_app_oracle;
mod utils;

use anyhow::{ensure, Context as _};
use browser_session_client::{
    check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
};
use iam_domain::port::totp::TotpStore as _;
use iam_infra::repository::{entity::users, totp::SeaOrmTotpStore};
use reqwest::{Method, StatusCode};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::json;
use std::sync::Arc;
use totp_app_oracle::{code, seed_from_uri, usable_step};

const PASSWORD: &str = "BrowserFixture-Password1a!";

async fn enroll_local_factor(
    writer: Arc<sea_orm::DatabaseConnection>,
    owner: &users::Model,
) -> anyhow::Result<([u8; 20], u64, String)> {
    // Arrange the real enrollment on the browser listener's writer and mounted
    // key. Authentication and factor consumption remain on the browser path.
    let (key_file, _files) = {
        let leases = common::listener_leases()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lease = leases
            .iter()
            .find(|lease| Arc::ptr_eq(&lease.fixture_db, &writer))
            .context("missing browser listener lease for enrollment")?;
        let key_file = lease
            .config
            .totp_key_file
            .clone()
            .context("missing browser listener TOTP key")?;
        let files = lease.pem_files.clone();
        drop(leases);
        (key_file, files)
    };
    let store = SeaOrmTotpStore::new(writer, Some(&key_file))?;
    let enrollment = store.begin(owner.id).await?;
    let seed = seed_from_uri(&enrollment.otpauth_uri)?;
    let step = usable_step(None).await?;
    let backup = store
        .confirm(
            owner.id,
            enrollment.id,
            owner
                .password_hash
                .as_deref()
                .context("missing enrollment owner's password hash")?,
            &code(&seed, step),
        )
        .await?;
    Ok((seed, step, backup))
}

async fn assert_bound_account(
    browser: &mut BrowserSession,
    expected: &serde_json::Value,
    github_linked: bool,
) -> anyhow::Result<()> {
    let account = browser.signed(Method::GET, "account").await?.send().await?;
    check_status(&account, StatusCode::OK, "B02 protected account read")?;
    no_store(&account)?;
    let mut expected = expected.clone();
    expected["github_linked"] = json!(github_linked);
    ensure!(
        safe_json(account).await? == expected,
        "B02 protected IAM read must return the real account, without credentials"
    );
    Ok(())
}

async fn reject_foreign_mutations(client: &reqwest::Client, base: &str) -> anyhow::Result<()> {
    for (operation, body) in [
        (
            "password",
            json!({"email": "csrf@example.invalid", "password": PASSWORD}),
        ),
        ("mfa", json!({"code": "000000"})),
        ("renew", json!({})),
        ("logout", json!({})),
    ] {
        let refusal = client
            .post(format!("{base}/api/browser/{operation}"))
            .header("Origin", "https://foreign.example.invalid")
            .header("Sec-Fetch-Site", "cross-site")
            .json(&body)
            .send()
            .await?;
        error(refusal, StatusCode::FORBIDDEN, "csrf_rejected").await?;
    }
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn b02_password_session_reads_real_account_and_missing_proof_is_denied() -> anyhow::Result<()>
{
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-password@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                email,
                PASSWORD,
                Some("browserowner"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let project = "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc";
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD, "return_to": project}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "B02 correct password")?;
            no_store(&login)?;
            browser.remember_cookies(&login)?;
            ensure!(
                browser.has_session(),
                "B02 finalization must set a fresh authenticated reference"
            );
            let finalized = safe_json(login).await?;
            ensure!(
                finalized
                    .as_object()
                    .is_some_and(|object| object.len() == 3)
                    && finalized["state"] == "authenticated"
                    && finalized["return_to"] == project,
                "B02 finalization must expose only state, safe user and normalized return target"
            );
            let expected = json!({
                "id": owner.id().to_string(), "username": "browserowner",
                "email": email, "avatar_url": null,
            });
            ensure!(
                finalized["user"] == expected,
                "B02 finalized identity must match the verified fixture"
            );
            assert_bound_account(&mut browser, &expected, false).await?;
            // Positive admission immediately above isolates the missing-proof check.
            let unbound = browser.request(Method::GET, "account").send().await?;
            error(unbound, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            let mut other_browser = BrowserSession::new(client, &base)?;
            other_browser.copy_session_from(&browser);
            let wrong_key = other_browser
                .signed(Method::GET, "account")
                .await?
                .send()
                .await?;
            error(wrong_key, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            assert_bound_account(&mut browser, &expected, false).await?;
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b03_unknown_and_wrong_password_have_identical_rejection_without_admission(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let known = "browser-rejection@example.invalid";
            fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                known,
                PASSWORD,
                Some("browserrejection"),
            )
            .await?;
            let oversized = format!("{}x", "é".repeat(2048));
            let expected = json!({"error": {
                "code": "invalid_credentials",
                "message": "The email address or password is incorrect.",
            }});
            for email in [known, "browser-unknown@example.invalid"] {
                for password in ["BrowserFixture-Wrong1a!", "", oversized.as_str()] {
                    let mut browser = BrowserSession::new(client.clone(), &base)?;
                    let refused = browser
                        .signed(Method::POST, "password")
                        .await?
                        .json(&json!({"email": email, "password": password}))
                        .send()
                        .await?;
                    let rejected =
                        error(refused, StatusCode::UNAUTHORIZED, "invalid_credentials").await?;
                    ensure!(
                        rejected == expected,
                        "B03 must return the same generic refusal"
                    );
                    ensure!(
                        !browser.has_session(),
                        "B03 pending challenge must not authenticate"
                    );
                    let account = browser.request(Method::GET, "account").send().await?;
                    error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
                    let challenge = browser
                        .request(Method::POST, "challenge")
                        .json(&json!({"operation": "account"}))
                        .send()
                        .await?;
                    error(challenge, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
                }
            }
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b04_password_needs_the_local_factor_before_protected_access() -> anyhow::Result<()> {
    let events = common::MockEventPublisher::new().as_arc();
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_with_events(
        events.clone(),
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-factor@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                email,
                PASSWORD,
                Some("browserfactor"),
            )
            .await?;
            let (seed, activation_step, _) = enroll_local_factor(fixture.db(), owner.model()).await?;
            events.clear_events();
            let mut browser = BrowserSession::new(client, &base)?;
            let pending = browser
                .signed_guided(Method::POST, "password")
                .await?
                .json(&json!({
                    "email": email, "password": PASSWORD, "return_to": "https://outside.example.invalid",
                }))
                .send()
                .await?;
            check_status(&pending, StatusCode::ACCEPTED, "B04 require local code")?;
            no_store(&pending)?;
            no_authenticated_cookie(&pending)?;
            browser.remember_cookies(&pending)?;
            ensure!(
                !browser.has_session(),
                "password must only establish a pending flow"
            );
            ensure!(
                safe_json(pending).await? == json!({"state": "mfa_required", "method": "totp"}),
                "pending response must contain only the required factor"
            );
            let denied = browser.request(Method::GET, "account").send().await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;

            let used_code = browser
                .signed(Method::POST, "mfa")
                .await?
                .json(&json!({"code": code(&seed, activation_step)}))
                .send()
                .await?;
            error(used_code, StatusCode::BAD_REQUEST, "invalid_code").await?;
            ensure!(
                !events.has_user_logged_in_event(),
                "B04 pending factors do not emit login events"
            );

            let step = usable_step(Some(activation_step)).await?;
            let verified = finalize_factor_once(&mut browser, &code(&seed, step)).await?;
            check_status(&verified, StatusCode::OK, "B04 accept local code")?;
            no_store(&verified)?;
            browser.remember_cookies(&verified)?;
            ensure!(
                browser.has_session(),
                "successful verification must establish a session"
            );
            let expected = json!({
                "id": owner.id().to_string(), "username": "browserfactor",
                "email": email, "avatar_url": null,
            });
            let finalized = safe_json(verified).await?;
            ensure!(
                finalized["user"] == expected && finalized["return_to"] == "/",
                "verified response must identify the fixture and keep navigation on-site"
            );
            assert_bound_account(&mut browser, &expected, false).await?;
            assert_single_session(&fixture, owner.id()).await?;
            assert_session_evidence(&fixture, owner.id(), true).await?;
            let logins = events.get_user_logged_in_events();
            ensure!(
                matches!(logins.as_slice(), [event] if event.aggregate_id == owner.id()),
                "B04 emits one login event for the verified owner after finalization"
            );
            Ok(())
        }),
    )
    .await
}

async fn assert_session_evidence(
    fixture: &common::TestFixture,
    owner: uuid::Uuid,
    requires_factor: bool,
) -> anyhow::Result<()> {
    let columns = fixture
        .db()
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT \
             COUNT(*) FILTER (WHERE column_name='guided_existing') AS guided, \
             COUNT(*) FILTER (WHERE column_name='local_factor_enrollment_id') AS factor \
             FROM information_schema.columns \
             WHERE table_schema='public' AND table_name='iam_browser_states'"
                .to_owned(),
        ))
        .await?
        .context("missing session evidence schema witness")?;
    ensure!(
        columns.try_get::<i64>("", "guided")? == 1
            && columns.try_get::<i64>("", "factor")? == 1,
        "session schema must expose guided_existing and local_factor_enrollment_id by those exact names"
    );
    let rows = fixture
        .db()
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT s.guided_existing, s.local_factor_enrollment_id, \
             t.enrollment_id AS active_enrollment_id \
             FROM iam_browser_states s \
             LEFT JOIN totp_credentials t \
               ON t.user_id=s.user_id AND t.last_used_step IS NOT NULL \
             WHERE s.user_id=$1 AND s.kind='session'",
            [owner.into()],
        ))
        .await?;
    ensure!(
        rows.len() == 1,
        "evidence must belong to exactly one established session"
    );
    let row = rows
        .first()
        .context("missing established session evidence")?;
    ensure!(
        row.try_get::<bool>("", "guided_existing")?,
        "the server must preserve the restrictive bootstrap marker through authentication"
    );
    let evidence: Option<uuid::Uuid> = row.try_get("", "local_factor_enrollment_id")?;
    let active: Option<uuid::Uuid> = row.try_get("", "active_enrollment_id")?;
    if requires_factor {
        ensure!(
            active.is_some() && evidence == active,
            "the established session must attest the exact local enrollment that satisfied MFA"
        );
    } else {
        ensure!(
            active.is_none() && evidence.is_none(),
            "password-only authentication must not invent local-factor evidence"
        );
    }
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn session_evidence_guided_password_preserves_server_owned_marker() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "guided-session-evidence@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                email,
                PASSWORD,
                Some("guidedsession"),
            )
            .await?;
            let mut browser = BrowserSession::new(client, &base)?;
            let login = browser
                .signed_guided(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "guided established-method sign-in")?;
            no_store(&login)?;
            browser.remember_cookies(&login)?;
            ensure!(
                browser.has_session(),
                "correct password must establish the session"
            );
            let result = safe_json(login).await?;
            let expected = json!({
                "id": owner.id().to_string(), "username": "guidedsession",
                "email": email, "avatar_url": null,
            });
            ensure!(
                result["state"] == "authenticated" && result["user"] == expected,
                "guided navigation must retain the independently authenticated account identity"
            );
            assert_bound_account(&mut browser, &expected, false).await?;
            assert_session_evidence(&fixture, owner.id(), false).await?;
            Ok(())
        }),
    )
    .await
}

async fn finalize_factor_once(
    browser: &mut BrowserSession,
    code: &str,
) -> anyhow::Result<reqwest::Response> {
    let body = json!({"code": code});
    let first = browser.signed(Method::POST, "mfa").await?.json(&body);
    let second = browser.signed(Method::POST, "mfa").await?.json(&body);
    let (first, second) = tokio::try_join!(first.send(), second.send())?;
    let (winner, refused) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    ensure!(
        matches!(
            refused.status(),
            StatusCode::CONFLICT | StatusCode::BAD_REQUEST
        ),
        "the competing finalization must be refused as an obsolete flow or used factor"
    );
    no_authenticated_cookie(&refused)?;
    Ok(winner)
}

async fn assert_single_session(
    fixture: &common::TestFixture,
    user: uuid::Uuid,
) -> anyhow::Result<()> {
    let counts = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS sessions FROM iam_browser_states WHERE user_id = $1 AND kind = 'session'",
            [user.into()],
        ))
        .await?
        .context("browser session count was not returned")?;
    let sessions: i64 = counts.try_get("", "sessions")?;
    ensure!(sessions == 1, "the factor must commit one browser session");
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn b11_challenge_accepts_same_origin_bootstrap_and_refuses_foreign_context(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let browser = BrowserSession::new(client.clone(), &base)?;
            for (origin, site) in [
                ("https://foreign.example.invalid", "cross-site"),
                ("https://foreign.example.invalid", "same-origin"),
                (browser.origin(), "cross-site"),
            ] {
                let refusal = browser.bootstrap(origin, site).send().await?;
                error(refusal, StatusCode::FORBIDDEN, "csrf_rejected").await?;
            }
            let missing_origin = client
                .post(format!("{base}/api/browser/challenge"))
                .header("Sec-Fetch-Site", "same-origin")
                .json(&json!({"operation": "password"}))
                .send()
                .await?;
            error(missing_origin, StatusCode::FORBIDDEN, "csrf_rejected").await?;
            reject_foreign_mutations(&client, &base).await?;
            // Bootstrap is the documented proofless exception, not authentication.
            let accepted = browser
                .bootstrap(browser.origin(), "same-origin")
                .send()
                .await?;
            check_status(
                &accepted,
                StatusCode::OK,
                "B11 same-origin proofless bootstrap",
            )?;
            no_store(&accepted)?;
            no_authenticated_cookie(&accepted)?;
            let body = safe_json(accepted).await?;
            ensure!(
                body["nonce"].is_string()
                    && body["key_id"].is_string()
                    && body["server_time"].is_number()
                    && body["expires_in"] == 60
                    && body.as_object().is_some_and(|object| object.len() == 4),
                "B11 bootstrap must return only the bounded public challenge context"
            );
            let account = browser.request(Method::GET, "account").send().await?;
            error(account, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b11_cross_site_protected_read_and_anonymous_upstream_access_are_refused(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let endpoint = format!("{base}/api/browser/account");
            let denied = client
                .get(&endpoint)
                .header("Sec-Fetch-Site", "same-origin")
                .send()
                .await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            for (origin, site) in [
                ("https://foreign.example.invalid", "same-origin"),
                (base.strip_suffix("/iam").unwrap_or(&base), "cross-site"),
            ] {
                let denied = client
                    .get(&endpoint)
                    .header("Origin", origin)
                    .header("Sec-Fetch-Site", site)
                    .send()
                    .await?;
                error(denied, StatusCode::FORBIDDEN, "csrf_rejected").await?;
            }
            Ok(())
        }),
    )
    .await
}

async fn verify_separate_session_retained(replacement: &mut BrowserSession) -> anyhow::Result<()> {
    let retained = replacement
        .signed(Method::GET, "account")
        .await?
        .send()
        .await?;
    check_status(
        &retained,
        StatusCode::OK,
        "B13 separate account stays admitted",
    )?;
    let retained_renewal = replacement
        .signed(Method::POST, "renew")
        .await?
        .json(&json!({}))
        .send()
        .await?;
    check_status(
        &retained_renewal,
        StatusCode::NO_CONTENT,
        "B13 separate renewal stays admitted",
    )?;
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn b13_confirmed_logout_ends_the_session_for_other_open_tabs() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-lifecycle@example.invalid";
            fixtures::DbFixtures::create_user_with_email_password(
                &fixture.db(),
                email,
                PASSWORD,
                Some("browserlifecycle"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "B13 authenticated prerequisite")?;
            browser.remember_cookies(&login)?;
            ensure!(
                browser.has_session(),
                "B13 requires an authenticated cookie"
            );

            let without_proof = browser
                .request(Method::POST, "renew")
                .json(&json!({}))
                .send()
                .await?;
            error(
                without_proof,
                StatusCode::UNAUTHORIZED,
                "session_unavailable",
            )
            .await?;

            let renewal = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(&renewal, StatusCode::NO_CONTENT, "B13 active renewal")?;
            no_store(&renewal)?;
            browser.remember_cookies(&renewal)?;

            // Both requests were prepared while the browser was signed in.
            let outstanding_read = browser
                .signed(Method::GET, "account")
                .await?
                .into_request_builder();
            let outstanding_renewal = browser
                .signed(Method::POST, "renew")
                .await?
                .json(&json!({}));
            let mut replacement = BrowserSession::new(client, &base)?;
            let replacement_login = replacement
                .signed(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&replacement_login, StatusCode::OK, "B13 separate sign-in")?;
            replacement.remember_cookies(&replacement_login)?;
            let logout = browser
                .signed(Method::POST, "logout")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(&logout, StatusCode::NO_CONTENT, "B13 bound logout")?;
            no_store(&logout)?;
            ensure!(
                !logout.headers().contains_key(reqwest::header::SET_COOKIE),
                "B13 logout must not erase a replacement session cookie"
            );
            replacement.remember_cookies(&logout)?;
            ensure!(
                replacement.has_session(),
                "B13 separate cookie must survive"
            );

            for operation in [outstanding_read, outstanding_renewal] {
                let denied = operation.send().await?;
                error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            }
            verify_separate_session_retained(&mut replacement).await
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b14_password_recovery_revokes_the_prior_browser_session() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "browser-recovery@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("browserrecovery"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "B14 authenticated prerequisite")?;
            browser.remember_cookies(&login)?;
            let user = safe_json(login).await?["user"].clone();
            assert_bound_account(&mut browser, &user, false).await?;

            let request = client
                .post(format!("{base}/api/auth/password/reset-request"))
                .json(&json!({"email": email}))
                .send()
                .await?;
            check_status(&request, StatusCode::OK, "B14 reset request accepted")?;
            assert_bound_account(&mut browser, &user, false).await?;

            let account_request = browser.signed(Method::GET, "account").await?;
            let recovery = fixtures::DbFixtures::password_reset_token()
                .valid(owner.id())
                .commit(db.clone())
                .await?;
            let confirmation = client
                .post(format!("{base}/api/auth/password/reset-confirm"))
                .json(&json!({"token": recovery.token(), "new_password": "NewBrowserRecovery2!"}))
                .send()
                .await?;
            check_status(
                &confirmation,
                StatusCode::OK,
                "B14 durable password recovery",
            )?;
            no_authenticated_cookie(&confirmation)?;

            let denied = account_request.send().await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            let denied = browser
                .request(Method::POST, "challenge")
                .json(&json!({"operation":"renew"}))
                .send()
                .await?;
            error(denied, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn b15_step_up_refreshes_session_with_password_and_totp() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "browser-step-up@example.invalid";
            let owner = fixtures::DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("browserstepup"),
            )
            .await?;
            let mut browser = BrowserSession::new(client.clone(), &base)?;
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "B15 sign-in prerequisite")?;
            browser.remember_cookies(&login)?;

            let wrong_pw = browser
                .signed(Method::POST, "step-up")
                .await?
                .json(&json!({"email": email, "password": "WrongPassword123!"}))
                .send()
                .await?;
            error(wrong_pw, StatusCode::UNAUTHORIZED, "invalid_credentials").await?;

            let pw_ok = browser
                .signed(Method::POST, "step-up")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&pw_ok, StatusCode::OK, "B15 non-TOTP password step-up")?;
            no_store(&pw_ok)?;
            let pw_body = safe_json(pw_ok).await?;
            ensure!(pw_body["max_age_secs"] == 300 && pw_body["step_up_verified_at"].is_string());

            let (seed, activation_step, _) = enroll_local_factor(db.clone(), owner.model()).await?;
            let pw_blocked = browser
                .signed(Method::POST, "step-up")
                .await?
                .json(&json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            error(pw_blocked, StatusCode::BAD_REQUEST, "invalid_code").await?;

            let next_step = usable_step(Some(activation_step)).await?;
            let totp_ok = browser
                .signed(Method::POST, "step-up")
                .await?
                .json(&json!({"code": code(&seed, next_step)}))
                .send()
                .await?;
            check_status(&totp_ok, StatusCode::OK, "B15 TOTP step-up")?;
            no_store(&totp_ok)?;
            let totp_body = safe_json(totp_ok).await?;
            ensure!(
                totp_body["max_age_secs"] == 300 && totp_body["step_up_verified_at"].is_string()
            );
            Ok(())
        }),
    )
    .await
}
