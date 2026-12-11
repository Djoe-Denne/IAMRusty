//! Browser signup publishes to the configured Kafka topic.
// The marker does not enable rustycog/kafka; select that feature for this test.
#![cfg(all(feature = "kafka", not(clippy)))]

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

use iam_configuration::{KafkaConfig, QueueConfig};
use rustycog::testing::TestKafkaFixture;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
#[serial_test::serial]
#[ignore = "requires Kafka testcontainer"]
async fn browser_signup_publishes_to_kafka() {
    let kafka = TestKafkaFixture::new().await.expect("Kafka fixture");
    let (host, port) = kafka
        .kafka
        .brokers
        .rsplit_once(':')
        .expect("fixture broker host and port");
    let queue = QueueConfig::Kafka(KafkaConfig {
        host: host.into(),
        port: port.parse().expect("fixture broker port"),
        user_events_topic: kafka.kafka.topic.clone(),
        enabled: true,
        ..KafkaConfig::default()
    });
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_with_queue(
        Arc::new(common::IAMRustyTestDescriptor),
        move |config| config.queue = queue,
    ))
    .await
    .expect("browser listener with Kafka publisher");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "kafka-signup@example.com";
            let username = "kafkasignup";
            browser_signup_client::register(client, &base, email, username)
                .await
                .expect("complete browser signup");
            let event = kafka
                .verify_event_published("user_signed_up", 15)
                .await
                .expect("signup event on the configured Kafka topic");
            let payload = &event["data"];
            for field in ["event_id", "user_id"] {
                assert!(payload[field]
                    .as_str()
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .is_some());
            }
            assert!(payload["occurred_at"].is_string());
            assert_eq!(payload["email"], email);
            assert_eq!(payload["username"], username);
            assert_eq!(payload["email_verified"], false);
        }),
    )
    .await;
}
