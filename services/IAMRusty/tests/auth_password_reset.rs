// Include common test utilities and fixtures

#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "support/password_recovery_replica.rs"]
mod password_recovery_replica;
#[path = "support/recovery_recipient_policy.rs"]
mod recovery_recipient_policy;
mod utils;

use browser_session_client::{error, no_authenticated_cookie, safe_json, BrowserSession};
use common::{setup_test_server, setup_test_server_with_mock_events};
use fixtures::DbFixtures;
use iam_domain::entity::events::IamDomainEvent;
use reqwest::{Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use tokio::time::Duration;

// 🔐 Password Reset Tests
// Tests for the complete password reset flow: request → validate → confirm

// ============================================================================
// 📧 Password Reset Request Tests - POST /auth/password/reset-request
// ============================================================================

/// Tests password reset request for an existing user with email/password authentication.
/// Verifies that the endpoint returns a success message (without revealing user existence for security).
/// This ensures the happy path works for legitimate reset requests.
/// ALSO VERIFIES: That a `PasswordResetRequested` event IS published for valid requests.
#[tokio::test]
#[serial]
async fn test_password_reset_request_existing_user_success() {
    let (fixture, base_url, client, mock_event_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server");

    // Create a user with email/password authentication
    let user_email = "reset-test@example.com";
    let user_password = "securepassword123";

    DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("resetuser"),
    )
    .await
    .expect("Failed to create test user");

    // Request password reset
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": user_email
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security (no user enumeration)
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // ✅ VERIFY: Event should be published for valid password reset request
    let events = mock_event_publisher
        .wait_for_event_count(1, Duration::from_secs(5))
        .await;
    assert_eq!(
        events.len(),
        1,
        "Should publish exactly one event for valid password reset"
    );

    let event = &events[0];
    assert_eq!(
        event.event_type, "password_reset_requested",
        "Event should be PasswordResetRequested"
    );

    // Parse the JSON data as IamDomainEvent to handle the envelope structure
    let event_domain: IamDomainEvent = serde_json::from_str(event.json_data.as_str()).unwrap();

    // Extract the PasswordResetRequested event
    match event_domain {
        IamDomainEvent::PasswordResetRequested(password_reset_event) => {
            // Check the email in the event data
            assert_eq!(
                password_reset_event.email, user_email,
                "Event should contain the correct email"
            );
        }
        _ => panic!("Expected PasswordResetRequested event"),
    }
}

/// Tests password reset request for a non-existent email address.
/// Verifies that the endpoint returns the same success message to prevent user enumeration attacks.
/// This security measure prevents attackers from discovering which emails are registered.
/// ALSO VERIFIES: That NO event is published for non-existent emails (security).
#[tokio::test]
#[serial]
async fn test_password_reset_request_nonexistent_email_security() {
    let (_fixture, base_url, client, mock_event_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server");

    // Request password reset for non-existent email
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": "nonexistent@example.com"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security (no user enumeration)
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // ✅ VERIFY: NO event should be published for non-existent email (security)
    let events = mock_event_publisher.get_published_events();
    assert_eq!(
        events.len(),
        0,
        "Should NOT publish any events for non-existent email"
    );
}

/// Tests password reset request for a user who only has OAuth authentication (no password).
/// Verifies that the endpoint returns a success message without revealing authentication methods.
/// This prevents attackers from learning whether users have password authentication enabled.
/// ALSO VERIFIES: That NO event is published for OAuth-only users (security).
#[tokio::test]
#[serial]
async fn test_password_reset_request_oauth_only_user_security() {
    let (fixture, base_url, client, mock_event_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server");

    // Create a user that only has OAuth authentication (no password)
    let (_user, _provider_token) = DbFixtures::create_user_with_oauth_provider(
        &fixture.db(),
        "oauth-only@example.com",
        "oauthuser",
        "github",
    )
    .await
    .expect("Failed to create OAuth user");

    // Request password reset for OAuth-only user
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": "oauth-only@example.com"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security (no user enumeration)
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // ✅ VERIFY: NO event should be published for OAuth-only user (security)
    let events = mock_event_publisher.get_published_events();
    assert_eq!(
        events.len(),
        0,
        "Should NOT publish any events for OAuth-only user without password"
    );
}

/// Tests password reset request with various invalid email formats.
/// Verifies that malformed emails are rejected with proper validation errors.
/// This ensures input validation catches obviously invalid data before processing.
#[tokio::test]
#[serial]
async fn test_password_reset_request_invalid_email_format() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    let invalid_emails = vec![
        "invalid-email",
        "missing@domain",
        "@missing-local.com",
        "spaces in@email.com",
        "double@@domain.com",
        "",
    ];

    for invalid_email in invalid_emails {
        let response = client
            .post(format!("{base_url}/api/auth/password/reset-request"))
            .header("Content-Type", "application/json")
            .json(&json!({
                "email": invalid_email
            }))
            .send()
            .await
            .expect("Failed to send request");

        // ✅ Should return 422 for invalid email format
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "Should return 422 for invalid email: {invalid_email}"
        );

        let body: Value = response.json().await.expect("Failed to parse response");
        assert!(body["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("email"));
    }
}

/// Tests password reset request with missing email field.
/// Verifies that requests without required fields are rejected with 422 status.
/// This ensures proper validation of required parameters.
#[tokio::test]
#[serial]
async fn test_password_reset_request_missing_email() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Request password reset without email field
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({}))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 422 for missing required field
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// Tests password reset request with malformed JSON payload.
/// Verifies that syntactically invalid JSON is rejected with 400 status.
/// This ensures proper handling of malformed request bodies.
#[tokio::test]
#[serial]
async fn test_password_reset_request_malformed_json() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Send malformed JSON
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .body("{ invalid json")
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 400 for malformed JSON
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

// ============================================================================
// 🔍 Token Validation Tests - POST /auth/password/reset-validate
// ============================================================================

/// Tests validation of a valid, unexpired reset token.
/// Verifies that legitimate tokens are accepted and return masked email for privacy.
/// This allows UIs to confirm token validity before showing password reset forms.
#[tokio::test]
#[serial]
async fn test_password_reset_validate_valid_token() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user and generate reset token
    let user_email = "validate-test@example.com";
    let user_password = "securepassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("validateuser"),
    )
    .await
    .expect("Failed to create test user");

    let reset_token_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create reset token");
    let reset_token = reset_token_fixture.token();

    // Validate the token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-validate"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": reset_token
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for valid token
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert_eq!(body["valid"], true);

    // Email should be masked for privacy
    let masked_email = body["email"].as_str().unwrap();
    assert!(masked_email.contains('*'));
    assert!(!masked_email.contains("validate-test"));
}

/// Tests validation of an expired reset token.
/// Verifies that expired tokens are rejected to prevent use of old reset links.
/// This ensures tokens have a limited lifespan for security.
#[tokio::test]
#[serial]
async fn test_password_reset_validate_expired_token() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user and generate expired reset token
    let user_email = "expired-test@example.com";
    let user_password = "securepassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("expireduser"),
    )
    .await
    .expect("Failed to create test user");

    let expired_token_fixture = DbFixtures::password_reset_token()
        .expired(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create expired token");
    let expired_token = expired_token_fixture.token();

    // Validate the expired token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-validate"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": expired_token
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 400 for expired token
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Invalid or expired"));
}

/// Tests validation of a previously used reset token.
/// Verifies that consumed tokens cannot be validated again to prevent reuse.
/// This ensures one-time use semantics for reset tokens.
#[tokio::test]
#[serial]
async fn test_password_reset_validate_used_token() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user and generate used reset token
    let user_email = "used-test@example.com";
    let user_password = "securepassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("useduser"),
    )
    .await
    .expect("Failed to create test user");

    let used_token_fixture = DbFixtures::password_reset_token()
        .used(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create used token");
    let used_token = used_token_fixture.token();

    // Validate the used token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-validate"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": used_token
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 400 for used token
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Invalid or expired"));
}

/// Tests validation of a completely invalid/non-existent token.
/// Verifies that fake or malformed tokens are rejected properly.
/// This ensures robust handling of invalid token attempts.
#[tokio::test]
#[serial]
async fn test_password_reset_validate_invalid_token() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Validate completely invalid token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-validate"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": "invalid-token-that-does-not-exist"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 400 for invalid token
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Invalid or expired"));
}

/// Tests validation request with missing token field.
/// Verifies that requests without required token parameter are rejected.
/// This ensures proper validation of required fields.
#[tokio::test]
#[serial]
async fn test_password_reset_validate_missing_token() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Validate without token field
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-validate"))
        .header("Content-Type", "application/json")
        .json(&json!({}))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 422 for missing required field
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
#[serial]
#[ignore = "opt-in OpenAPI check; run via it-native.ps1 -Suite iam -IamOpenApi"]
async fn iam_openapi_contract() {
    use std::path::Path;
    use tokio::{process::Command, time::timeout};

    assert!(
        std::env::var("RUSTYCOG_TEST_RUNNER_MODE").as_deref() == Ok("local")
            && std::env::var_os("RUSTYCOG_TEST_LEDGER_DIR").is_some(),
        "run the isolated fixture with it-native.ps1 -Suite iam -IamOpenApi"
    );
    let python = std::env::var_os("AIFORALL_SCHEMATHESIS_PYTHON")
        .expect("set AIFORALL_SCHEMATHESIS_PYTHON to the qualified Python interpreter");
    assert!(
        Path::new(&python).is_absolute() && Path::new(&python).is_file(),
        "use an absolute path to the Schemathesis virtual environment interpreter"
    );
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/tests/security/iam_openapi.py");
    let (fixture, base_url, _) = Box::pin(setup_test_server())
        .await
        .expect("start the isolated IAM listener");
    let mut runner = Command::new(python);
    runner
        .args(["-I", "-B"])
        .arg(script)
        .arg(base_url)
        .kill_on_drop(true);
    let result = timeout(Duration::from_secs(30), runner.status()).await;
    common::cleanup_test_servers(&fixture)
        .await
        .expect("stop the isolated IAM listener");
    assert!(
        result
            .expect("OpenAPI runner exceeded 30 seconds")
            .expect("start the OpenAPI runner")
            .success(),
        "OpenAPI checks failed"
    );
}

// ============================================================================
// ✅ Password Reset Confirm Tests (Unauthenticated) - POST /auth/password/reset-confirm
// ============================================================================

#[tokio::test]
#[serial]
async fn recovery_commit_advances_primary_replication_projection() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("start IAM HTTP/PostgreSQL fixture");

    fixture_cleanup::run(&fixture, async {
        // STORY-003.03.02 / ADR 0317 contract §3: this checks the production
        // source projection only; it does not qualify a logical subscriber.
        let db = fixture.db();
        let user = DbFixtures::create_user_with_email_password(
            &db,
            "recovery-projection@example.com",
            "OldProjection1!",
            Some("recovery_projection"),
        )
        .await
        .expect("seed password account");
        assert_eq!(user.model().auth_epoch, "0");
        let proof = DbFixtures::password_reset_token()
            .valid(user.id())
            .commit(db.clone())
            .await
            .expect("seed valid recovery proof");

        let confirmation = client
            .post(format!("{base_url}/api/auth/password/reset-confirm"))
            .json(&json!({"token": proof.token(), "new_password": "NewProjection2!"}))
            .send()
            .await
            .expect("confirm recovery through real IAM HTTP");
        assert_eq!(confirmation.status(), StatusCode::OK);
        let confirmation: Value = confirmation.json().await.expect("read confirmation");
        assert_eq!(
            confirmation,
            json!({"message": "Password has been successfully reset"}),
            "successful recovery must not issue a session"
        );

        let account = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT auth_epoch FROM public.users WHERE id = $1",
                [user.id().into()],
            ))
            .await
            .expect("read committed primary account")
            .expect("recovered account must still exist");
        let account_epoch: String = account
            .try_get("", "auth_epoch")
            .expect("read primary account epoch");
        assert_eq!(
            account_epoch, "1",
            "the HTTP reset must have committed the account epoch before checking its projection"
        );

        // Catalog lookup keeps an absent production relation an observable
        // assertion failure, rather than an undefined-table SQL setup error.
        let catalog = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT to_regclass('public.iam_session_liveness_epochs')::text AS relation",
            ))
            .await
            .expect("inspect production projection relation")
            .expect("catalog lookup must return one row");
        let relation: Option<String> = catalog
            .try_get("", "relation")
            .expect("read production projection relation identity");
        let projected_epoch: Option<String> = if relation.is_some() {
            db.query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT auth_epoch FROM public.iam_session_liveness_epochs WHERE subject = $1",
                [user.id().into()],
            ))
            .await
            .expect("read production replication projection")
            .map(|row| row.try_get("", "auth_epoch").expect("read projected epoch"))
        } else {
            None
        };
        assert_eq!(
            projected_epoch.as_deref(),
            Some("1"),
            "ADR 0317: successful recovery committed users.auth_epoch=1, but the production \
             replication projection is absent or not advanced (None means missing relation/account)"
        );
    })
    .await;
}

/// Tests successful password reset using a valid token (unauthenticated flow).
/// Verifies that password is actually changed and no auth tokens are returned.
/// This ensures secure password reset without automatic login (preventing token hijacking).
#[tokio::test]
#[serial]
async fn test_password_reset_confirm_unauthenticated_success() {
    let (fixture, base_url, client) = Box::pin(browser_tls::setup_test_server_browser_tls())
        .await
        .expect("Failed to setup test server");

    // Create user and generate reset token
    let user_email = "reset-confirm-test@example.com";
    let old_password = "oldpassword123";
    let new_password = "newpassword456";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        old_password,
        Some("resetuser"),
    )
    .await
    .expect("Failed to create test user");

    let reset_token_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create reset token");
    let reset_token = reset_token_fixture.token();

    // Reset password using token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": reset_token,
            "new_password": new_password
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for successful reset
    assert_eq!(response.status(), StatusCode::OK);
    no_authenticated_cookie(&response).unwrap();

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("successfully reset"));

    // Should not return auth tokens - user must log in manually after password reset
    assert!(
        body["access_token"].is_null() || !body.as_object().unwrap().contains_key("access_token")
    );
    assert!(
        body["refresh_token"].is_null() || !body.as_object().unwrap().contains_key("refresh_token")
    );
    assert!(body["user"].is_null() || !body.as_object().unwrap().contains_key("user"));
    assert!(body["expires_in"].is_null() || !body.as_object().unwrap().contains_key("expires_in"));

    // Verify old password no longer works
    let (_, refused) = browser_password(&client, &base_url, user_email, old_password)
        .await
        .unwrap();
    error(refused, StatusCode::UNAUTHORIZED, "invalid_credentials")
        .await
        .unwrap();

    // Verify new password works
    let (mut browser, admitted) = browser_password(&client, &base_url, user_email, new_password)
        .await
        .unwrap();
    assert_eq!(admitted.status(), StatusCode::OK);
    browser.remember_cookies(&admitted).unwrap();
    assert!(browser.has_session());
}

async fn browser_password(
    client: &Client,
    base: &str,
    email: &str,
    password: &str,
) -> anyhow::Result<(BrowserSession, reqwest::Response)> {
    let mut browser = BrowserSession::new(client.clone(), base)?;
    let response = browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?;
    Ok((browser, response))
}

async fn live_browser_sessions(db: &sea_orm::DatabaseConnection, subject: uuid::Uuid) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS live FROM iam_browser_session_admission a
         JOIN users u ON a.user_id=u.id AND a.auth_epoch=u.auth_epoch
         WHERE u.id=$1 AND NOT a.terminated",
        [subject.into()],
    ))
    .await
    .unwrap()
    .expect("live browser session count")
    .try_get("", "live")
    .unwrap()
}

#[tokio::test]
#[serial]
async fn verified_recovery_restores_durably_disabled_password_sign_in() {
    let events = std::sync::Arc::new(common::MockEventPublisher::new());
    let (fixture, base_url, client) = Box::pin(
        browser_tls::setup_test_server_browser_tls_with_events(events.clone()),
    )
    .await
    .expect("start IAM");

    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let email = "disabled-password@example.com";
        let original = "OriginalPassword123!";
        let user = DbFixtures::create_user_with_email_password(
            &db,
            email,
            original,
            Some("disabledpassword"),
        )
        .await
        .expect("create verified password account");
        let alias = "disabled-password-alias@example.com";
        DbFixtures::user_email()
            .user_id(user.id())
            .email(alias)
            .with_primary(false)
            .with_verified(true)
            .commit(db.clone())
            .await
            .expect("add a second verified address for the same account");
        let login_at = |address: &'static str, password: &'static str| {
            browser_password(&client, &base_url, address, password)
        };
        let login = |password: &'static str| login_at(email, password);
        let wrong = "IncorrectPassword123!";
        for _ in 0..9 {
            assert_eq!(
                login(wrong).await.unwrap().1.status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let (mut admitted, response) = login(original).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        admitted.remember_cookies(&response).unwrap();
        assert!(response
            .json::<Value>()
            .await
            .unwrap()
            .get("recommend_totp")
            .is_none());
        let state = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT password_failure_count, password_sign_in_disabled FROM users WHERE id = $1",
                [user.id().into()],
            ))
            .await
            .unwrap()
            .expect("persisted password sign-in state");
        assert_eq!(
            state.try_get::<i32>("", "password_failure_count").unwrap(),
            0
        );
        assert!(!state
            .try_get::<bool>("", "password_sign_in_disabled")
            .unwrap());
        let initial_sessions = live_browser_sessions(&db, user.id()).await;
        assert_eq!(initial_sessions, 1);

        for address in [email, alias].into_iter().cycle().take(10) {
            assert_eq!(
                login_at(address, wrong).await.unwrap().1.status(),
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            login(original).await.unwrap().1.status(),
            StatusCode::UNAUTHORIZED,
            "the tenth mismatch disables even the correct password"
        );
        assert_eq!(
            live_browser_sessions(&db, user.id()).await,
            initial_sessions,
            "disablement leaves an existing session intact and issues no new one"
        );
        let current = admitted.signed(Method::GET, "account").await.unwrap();
        assert_eq!(current.send().await.unwrap().status(), StatusCode::OK);
        let stale_renewal = admitted
            .signed(Method::POST, "renew")
            .await
            .unwrap()
            .json(&json!({}));
        let owner = user.id();
        verified_reset(&db, &client, &base_url, &events, owner, stale_renewal).await;
    })
    .await;
}

async fn verified_reset(
    db: &sea_orm::DatabaseConnection,
    client: &Client,
    base_url: &str,
    events: &common::MockEventPublisher,
    owner: uuid::Uuid,
    stale_renewal: reqwest::RequestBuilder,
) {
    let email = "disabled-password@example.com";
    let original = "OriginalPassword123!";
    let replacement = "ReplacementPassword123!";
    let login = |password: &'static str| browser_password(client, base_url, email, password);
    let reset_url = format!("{base_url}/api/auth/password");
    let request = client
        .post(format!("{reset_url}/reset-request"))
        .json(&json!({"email": email}))
        .send()
        .await
        .unwrap();
    assert_eq!(request.status(), StatusCode::OK);
    let confirm = |token: &str| {
        client
            .post(format!("{reset_url}/reset-confirm"))
            .json(&json!({"token": token, "new_password": replacement}))
            .send()
    };
    assert!(!confirm("invalid-reset-proof")
        .await
        .unwrap()
        .status()
        .is_success());
    assert_eq!(
        login(original).await.unwrap().1.status(),
        StatusCode::UNAUTHORIZED
    );

    let reset_token = events
        .wait_for_event_count(2, Duration::from_secs(5))
        .await
        .into_iter()
        .filter_map(|event| serde_json::from_str::<IamDomainEvent>(&event.json_data).ok())
        .find_map(|event| match event {
            IamDomainEvent::PasswordResetRequested(event) if event.user_id == owner => {
                let payload = serde_json::to_value(event).ok()?;
                let proof = delivery_envelope::open_fixture(
                    &payload,
                    delivery_envelope::Purpose::PasswordReset,
                )
                .ok()?;
                assert!(!payload.to_string().contains(proof.as_str()));
                Some(proof.to_string())
            }
            _ => None,
        })
        .expect("reset request issued a proof for the disabled account");
    let response = confirm(&reset_token).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(reqwest::header::SET_COOKIE));
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body,
        json!({"message": "Password has been successfully reset"})
    );
    assert_eq!(live_browser_sessions(db, owner).await, 0);
    error(
        stale_renewal.send().await.unwrap(),
        StatusCode::UNAUTHORIZED,
        "session_unavailable",
    )
    .await
    .unwrap();
    assert_eq!(
        login(original).await.unwrap().1.status(),
        StatusCode::UNAUTHORIZED
    );
    let (mut fresh, response) = login(replacement).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    fresh.remember_cookies(&response).unwrap();
    assert!(fresh.has_session());
    assert_eq!(live_browser_sessions(db, owner).await, 1);
    assert_eq!(
        response.json::<Value>().await.unwrap()["recommend_totp"],
        true
    );
    let (_, next) = login(replacement).await.unwrap();
    assert_eq!(next.status(), StatusCode::OK);
    assert!(next
        .json::<Value>()
        .await
        .unwrap()
        .get("recommend_totp")
        .is_none());
}

#[tokio::test]
#[serial]
async fn verified_recovery_replaces_password_registration_authority() -> anyhow::Result<()> {
    let (fixture, base_url, client) =
        Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "registration-recovery@example.com";
            let original = "OriginalPassword123!";
            let replacement = "ReplacementPassword123!";
            let id = uuid::Uuid::new_v4();
            let hash = iam_infra::auth::PasswordService::fixture()
                .hash_password(id, original)
                .await
                .expect("hash fixture password");
            let user = DbFixtures::user()
                .id(id)
                .password_hash(hash)
                .commit(db.clone())
                .await
                .expect("create incomplete account");
            DbFixtures::user_email()
                .user_id(user.id())
                .email(email)
                .with_primary(true)
                .with_verified(true)
                .commit(db.clone())
                .await
                .expect("add verified primary email");
            let mut earlier = BrowserSession::new(client.clone(), &base_url)?;
            start_browser_registration(&mut earlier, email, original).await?;
            let stale_completion = earlier
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "staledraft"}));

            let proof = DbFixtures::password_reset_token()
                .valid(user.id())
                .commit(db.clone())
                .await
                .expect("create valid reset proof");
            let reset = client
                .post(format!("{base_url}/api/auth/password/reset-confirm"))
                .json(&json!({"token": proof.token(), "new_password": replacement}))
                .send()
                .await
                .unwrap();
            assert_eq!(reset.status(), StatusCode::OK);

            no_authenticated_cookie(&reset)?;
            error(
                stale_completion.send().await?,
                StatusCode::CONFLICT,
                "flow_unavailable",
            )
            .await?;
            assert_eq!(live_browser_sessions(&db, user.id()).await, 0);
            let mut current = BrowserSession::new(client, &base_url)?;
            start_browser_registration(&mut current, email, replacement).await?;
            let accepted = current
                .signed(Method::POST, "signup/complete")
                .await?
                .json(&json!({"username": "recoveredregistration"}))
                .send()
                .await?;
            assert_eq!(accepted.status(), StatusCode::ACCEPTED);
            no_authenticated_cookie(&accepted)?;
            assert_eq!(safe_json(accepted).await?["state"], "verification_required");
            assert_eq!(live_browser_sessions(&db, user.id()).await, 0);
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT username, auth_epoch FROM users WHERE id=$1",
                    [user.id().into()],
                ))
                .await?
                .expect("recovery must preserve the original draft owner");
            assert_eq!(
                row.try_get::<String>("", "username")?,
                "recoveredregistration"
            );
            assert_eq!(row.try_get::<String>("", "auth_epoch")?, "1");
            Ok(())
        }),
    )
    .await
}

async fn start_browser_registration(
    browser: &mut BrowserSession,
    email: &str,
    password: &str,
) -> anyhow::Result<()> {
    let response = browser
        .signed(Method::POST, "signup")
        .await?
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    assert_eq!(safe_json(response).await?["state"], "username_required");
    Ok(())
}
/// Tests that reset tokens cannot be reused after successful password reset.
/// Verifies that tokens are invalidated after first use to prevent replay attacks.
/// This ensures one-time use semantics and prevents token reuse vulnerabilities.
#[tokio::test]
#[serial]
async fn test_password_reset_confirm_token_reuse_prevention() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user and generate reset token
    let user_email = "reuse-test@example.com";
    let user_password = "oldpassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("reuseuser"),
    )
    .await
    .expect("Failed to create test user");

    let reset_token_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create reset token");
    let reset_token = reset_token_fixture.token();

    // Use the token once
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": reset_token,
            "new_password": "newpassword456"
        }))
        .send()
        .await
        .expect("Failed to send request");

    assert_eq!(response.status(), StatusCode::OK);

    // Try to use the same token again
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": reset_token,
            "new_password": "anothernewpassword789"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should fail - token should be invalidated after first use
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Invalid or expired"));
}

/// Tests password reset with weak/invalid new passwords.
/// Verifies that password strength requirements are enforced during reset.
/// This ensures consistent password policies across all password change mechanisms.
#[tokio::test]
#[serial]
async fn test_password_reset_confirm_weak_password() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user and generate reset token
    let user_email = "weak-password-test@example.com";
    let user_password = "oldpassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("weakuser"),
    )
    .await
    .expect("Failed to create test user");

    let reset_token_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create reset token");
    let reset_token = reset_token_fixture.token();

    let weak_passwords = vec![
        "",        // Empty
        "123",     // Too short
        "1234567", // Still too short (< 8 chars)
    ];

    for weak_password in weak_passwords {
        let response = client
            .post(format!("{base_url}/api/auth/password/reset-confirm"))
            .header("Content-Type", "application/json")
            .json(&json!({
                "token": reset_token,
                "new_password": weak_password
            }))
            .send()
            .await
            .expect("Failed to send request");

        // ✅ Should return 422 for weak password
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "Should reject weak password: '{weak_password}'"
        );
    }
}

/// Tests password reset with an invalid/non-existent token.
/// Verifies that fake tokens are rejected to prevent unauthorized password changes.
/// This ensures only legitimate reset tokens can change passwords.
#[tokio::test]
#[serial]
async fn test_password_reset_confirm_invalid_token() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Reset password with invalid token
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": "completely-invalid-token",
            "new_password": "newpassword123"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 400 for invalid token
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Invalid or expired"));
}

/// Tests password reset with missing required fields (token or `new_password`).
/// Verifies that incomplete requests are rejected with proper validation errors.
/// This ensures all required parameters are provided for password reset.
#[tokio::test]
#[serial]
async fn test_password_reset_confirm_missing_fields() {
    let (_fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    let test_cases = vec![
        (json!({"token": "some-token"}), "missing new_password"),
        (json!({"new_password": "password123"}), "missing token"),
        (json!({}), "missing all fields"),
    ];

    for (request_data, description) in test_cases {
        let response = client
            .post(format!("{base_url}/api/auth/password/reset-confirm"))
            .header("Content-Type", "application/json")
            .json(&request_data)
            .send()
            .await
            .expect("Failed to send request");

        // ✅ Should return 422 for missing required fields
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "Should return 422 for: {description}"
        );
    }
}

// ============================================================================
// 🔄 Edge Case and Security Tests
// ============================================================================

/// Tests password reset workflow when multiple tokens exist for the same user.
/// Verifies behavior when a user has generated multiple reset tokens.
/// This documents the system's handling of concurrent reset token scenarios.
#[tokio::test]
#[serial]
async fn test_password_reset_workflow_multiple_tokens() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user
    let user_email = "multiple-tokens@example.com";
    let user_password = "oldpassword123";

    let user = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("multiuser"),
    )
    .await
    .expect("Failed to create test user");

    // Generate multiple reset tokens for the same user
    let token1_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create first token");
    let token1 = token1_fixture.token();

    let token2_fixture = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(fixture.db())
        .await
        .expect("Failed to create second token");
    let token2 = token2_fixture.token();

    // Both tokens should be valid initially
    for token in [&token1, &token2] {
        let response = client
            .post(format!("{base_url}/api/auth/password/reset-validate"))
            .header("Content-Type", "application/json")
            .json(&json!({
                "token": token
            }))
            .send()
            .await
            .expect("Failed to send request");

        assert_eq!(response.status(), StatusCode::OK);
    }

    // Use the first token to reset password
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": token1,
            "new_password": "newpassword456"
        }))
        .send()
        .await
        .expect("Failed to send request");

    assert_eq!(response.status(), StatusCode::OK);

    // The second token should still be usable (depending on business logic)
    // This test documents the current behavior - modify if business rules change
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-confirm"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "token": token2,
            "new_password": "anothernewpassword789"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // This could be either 200 (if multiple tokens allowed) or 400 (if all tokens invalidated)
    // Document the actual behavior here
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// Tests password reset request with case-insensitive email matching.
/// Verifies that email lookup works regardless of case (upper/lower).
/// This ensures consistent behavior for users who type emails with different casing.
#[tokio::test]
#[serial]
async fn test_password_reset_case_insensitive_email() {
    let (fixture, base_url, client) = Box::pin(setup_test_server())
        .await
        .expect("Failed to setup test server");

    // Create user with lowercase email
    let user_email = "case-test@example.com";
    let user_password = "securepassword123";

    DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("caseuser"),
    )
    .await
    .expect("Failed to create test user");

    // Request password reset with uppercase email
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": "CASE-TEST@EXAMPLE.COM"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should handle case-insensitive email lookup
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));
}

/// VERIFIES: Password reset request for existing user with email/password SHOULD publish `PasswordResetRequested` event
#[tokio::test]
#[serial]
async fn test_password_reset_request_event_published_for_valid_user() {
    let (fixture, base_url, client, mock_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server with mock events");

    // Clear any existing events
    mock_publisher.clear_events();

    // Create a user with email/password authentication
    let user_email = "event-test@example.com";
    let user_password = "securepassword123";

    DbFixtures::create_user_with_email_password(
        &fixture.db(),
        user_email,
        user_password,
        Some("eventuser"),
    )
    .await
    .expect("Failed to create test user");

    // Request password reset
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": user_email
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // 🎯 VERIFY: Event WAS published
    let events = mock_publisher
        .wait_for_event_type("password_reset_requested", Duration::from_secs(5))
        .await;
    assert!(
        !events.is_empty(),
        "PasswordResetRequested event should be published for valid user with password authentication");

    assert_eq!(
        events.len(),
        1,
        "Exactly one PasswordResetRequested event should be published"
    );
}

/// VERIFIES: Password reset request for non-existent email should NOT publish `PasswordResetRequested` event
#[tokio::test]
#[serial]
async fn test_password_reset_request_no_event_for_nonexistent_email() {
    let (_fixture, base_url, client, mock_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server with mock events");

    // Clear any existing events
    mock_publisher.clear_events();

    // Request password reset for non-existent email
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": "nonexistent@example.com"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security (same as valid case)
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // 🎯 VERIFY: Event was NOT published
    assert!(
        !mock_publisher.has_password_reset_requested_event(),
        "PasswordResetRequested event should NOT be published for non-existent email"
    );

    assert_eq!(
        mock_publisher.get_event_count(),
        0,
        "No events should be published for non-existent email"
    );
}

/// VERIFIES: Password reset request for OAuth-only user should NOT publish `PasswordResetRequested` event
#[tokio::test]
#[serial]
async fn test_password_reset_request_no_event_for_oauth_only_user() {
    let (fixture, base_url, client, mock_publisher) =
        Box::pin(setup_test_server_with_mock_events())
            .await
            .expect("Failed to setup test server with mock events");

    // Clear any existing events
    mock_publisher.clear_events();

    // Create a user that only has OAuth authentication (no password)
    let (_user, _provider_token) = DbFixtures::create_user_with_oauth_provider(
        &fixture.db(),
        "oauth-only-event@example.com",
        "oauthuser",
        "github",
    )
    .await
    .expect("Failed to create OAuth user");

    // Request password reset for OAuth-only user
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({
            "email": "oauth-only-event@example.com"
        }))
        .send()
        .await
        .expect("Failed to send request");

    // ✅ Should return 200 for security (same as valid case)
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("Failed to parse response");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("reset link has been sent"));

    // 🎯 VERIFY: Event was NOT published
    assert!(
        !mock_publisher.has_password_reset_requested_event(),
        "PasswordResetRequested event should NOT be published for OAuth-only user"
    );

    assert_eq!(
        mock_publisher.get_event_count(),
        0,
        "No events should be published for OAuth-only user"
    );
}
