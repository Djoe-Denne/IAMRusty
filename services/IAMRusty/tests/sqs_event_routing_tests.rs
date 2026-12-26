#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_signup_client.rs"]
mod browser_signup_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;

use async_trait::async_trait;
use iam_configuration::{AppConfig, QueueConfig, ServerConfig};
use iammigration::{Migrator, MigratorTrait};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

use fixtures::DbFixtures;
use rustycog::testing::{ServiceTestDescriptor, TestFixture};

const TELEGRAPH_QUEUE: &str = "test-telegraph-events";
const DEFAULT_QUEUE: &str = "test-iam-default-events";

struct IamSqsTestDescriptor;

#[async_trait]
impl ServiceTestDescriptor<TestFixture> for IamSqsTestDescriptor {
    type Config = AppConfig;

    async fn build_app(
        &self,
        _config: AppConfig,
        _server_config: ServerConfig,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn run_app(&self, config: AppConfig, server_config: ServerConfig) -> anyhow::Result<()> {
        Box::pin(iam_setup::app::build_and_run(config, server_config, None)).await
    }

    async fn run_migrations_up(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        Migrator::up(connection, None).await?;
        Ok(())
    }

    async fn run_migrations_down(
        &self,
        connection: &sea_orm::DatabaseConnection,
    ) -> anyhow::Result<()> {
        Migrator::down(connection, None).await?;
        Ok(())
    }

    fn has_db(&self) -> bool {
        true
    }

    fn has_sqs(&self) -> bool {
        true
    }

    fn has_openfga(&self) -> bool {
        false
    }
}

async fn setup_sqs_test_server() -> anyhow::Result<(TestFixture, String, Client)> {
    Box::pin(browser_tls::setup_test_server_browser_tls_with_queue(
        Arc::new(IamSqsTestDescriptor),
        |config| {
            let QueueConfig::Sqs(sqs) = &mut config.queue else {
                panic!("IAM routing fixture requires SQS configuration");
            };
            sqs.enabled = true;
        },
    ))
    .await
}

async fn clear_routing_queues(fixture: &TestFixture) {
    let sqs = fixture.sqs();
    let _ = sqs.get_all_messages_from_queue(TELEGRAPH_QUEUE, 1).await;
    let _ = sqs.get_all_messages_from_queue(DEFAULT_QUEUE, 1).await;
}

async fn wait_for_single_event(fixture: &TestFixture, expected_event_type: &str) -> Value {
    let messages = fixture
        .sqs()
        .wait_for_messages_from_queue(TELEGRAPH_QUEUE, 1, 10)
        .await
        .expect("expected event to be published to Telegraph queue");

    let event: Value = serde_json::from_str(&messages[0]).expect("SQS message should be JSON");
    assert_eq!(event["event_type"], expected_event_type);

    let default_messages = fixture
        .sqs()
        .get_all_messages_from_queue(DEFAULT_QUEUE, 1)
        .await
        .expect("default queue should be readable");
    assert!(
        default_messages.is_empty(),
        "mapped IAM event should not be routed through the default queue"
    );

    event
}

fn event_payload(event: &Value) -> &Value {
    &event["data"]["data"]
}

#[tokio::test]
#[serial]
async fn routes_iam_events_to_telegraph_queue() {
    let (fixture, base_url, client) = setup_sqs_test_server()
        .await
        .expect("failed to setup IAM SQS test server");
    fixture_cleanup::run(
        &fixture,
        Box::pin(assert_signup_and_reset_events(&fixture, &base_url, client)),
    )
    .await;
}

async fn assert_signup_and_reset_events(fixture: &TestFixture, base_url: &str, client: Client) {
    clear_routing_queues(fixture).await;
    let short_id = &Uuid::new_v4().to_string()[..8];
    let email = format!("sqs-user-{short_id}@example.com");
    let username = format!("sqsuser{short_id}");
    browser_signup_client::register(client.clone(), base_url, &email, &username)
        .await
        .expect("complete browser signup");
    let event = wait_for_single_event(fixture, "user_signed_up").await;
    for field in ["event_id", "aggregate_id"] {
        assert!(event[field]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .is_some());
    }
    assert!(event["occurred_at"].is_string());
    assert_sealed_message(&event, delivery_envelope::Purpose::SignUp);
    let payload = event_payload(&event);
    assert_eq!(payload["user_id"], event["aggregate_id"]);
    assert_eq!(payload["email_verified"], false);
    assert_eq!(payload["email"], email);
    assert_eq!(payload["username"], username);
    clear_routing_queues(fixture).await;

    let short_id = &Uuid::new_v4().to_string()[..8];
    let email = format!("sqs-reset-{short_id}@example.com");
    DbFixtures::create_user_with_email_password(
        &fixture.db(),
        &email,
        "securePassword123",
        Some("sqsresetuser"),
    )
    .await
    .expect("failed to create test user");

    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .header("Content-Type", "application/json")
        .json(&json!({ "email": email }))
        .send()
        .await
        .expect("failed to request password reset");
    assert_eq!(response.status(), StatusCode::OK);

    let event = wait_for_single_event(fixture, "password_reset_requested").await;
    assert_sealed_message(&event, delivery_envelope::Purpose::PasswordReset);
    assert_eq!(
        event_payload(&event)["email"].as_str(),
        Some(email.as_str())
    );
}

fn assert_sealed_message(event: &serde_json::Value, purpose: delivery_envelope::Purpose) {
    let data = event_payload(event);
    assert_eq!(event["version"], 2);
    assert_eq!(event["event_id"], data["event_id"]);
    assert_eq!(event["aggregate_id"], data["aggregate_id"]);
    let proof = delivery_envelope::open_fixture(&event["data"], purpose)
        .expect("Telegraph can open the test delivery");
    let wire = event.to_string();
    assert!(!wire.contains(proof.as_str()));
    assert!(data.get("reset_token").is_none());
    assert!(data.get("verification_token").is_none());
    assert!(data.get("verification_url").is_none());
}

#[tokio::test]
#[serial]
async fn routes_user_email_verified_to_telegraph_queue() {
    let (fixture, base_url, client) = setup_sqs_test_server()
        .await
        .expect("failed to setup IAM SQS test server");
    fixture_cleanup::run(
        &fixture,
        Box::pin(assert_email_verified_event(&fixture, &base_url, client)),
    )
    .await;
}

async fn assert_email_verified_event(fixture: &TestFixture, base_url: &str, client: Client) {
    use sea_orm::ConnectionTrait;

    clear_routing_queues(fixture).await;

    let db = fixture.db();
    let user = DbFixtures::user()
        .username("sqsverified")
        .commit(db.clone())
        .await
        .expect("failed to create user");
    let user_email = DbFixtures::user_email()
        .user_id(user.id())
        .email("sqs-verified@example.com")
        .with_primary(true)
        .with_verified(false)
        .commit(db.clone())
        .await
        .expect("failed to create user email");

    let verification_token = "sqs_verification_token";
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        "INSERT INTO user_email_verification (id, email, token_digest, expires_at, created_at, address_id, user_id)
         SELECT $1, email, $2, NOW() + INTERVAL '1 hour', NOW(), id, user_id
           FROM user_emails WHERE email = $3",
        [
            Uuid::new_v4().into(),
            iam_domain::entity::email_verification::EmailVerification::digest(verification_token).into(),
            user_email.email().into(),
        ],
    ))
    .await
    .expect("failed to create verification record");

    let response = client
        .post(format!("{base_url}/api/auth/verify"))
        .json(&serde_json::json!({
            "email": "sqs-verified@example.com",
            "token": verification_token,
        }))
        .send()
        .await
        .expect("failed to verify email");
    assert_eq!(response.status(), StatusCode::OK);

    let event = wait_for_single_event(fixture, "user_email_verified").await;
    assert_eq!(
        event_payload(&event)["email"].as_str(),
        Some("sqs-verified@example.com")
    );
}
