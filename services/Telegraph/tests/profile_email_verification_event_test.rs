//! Exercise only the dedicated event-to-SMTP boundary; do not open the link.

mod common;

use std::time::Duration;

use common::fixtures::sqs_scenario::SqsEventScenario;
use iam_events::{AuthenticatorChanged, ProfileEmailVerificationRequested};
use serial_test::serial;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn profile_verification_intent_sends_to_the_exact_address() {
    let scenario = SqsEventScenario::start()
        .await
        .expect("start isolated Telegraph event fixture");
    let recipient = "profile.proof@example.com";
    let link = format!("https://verify.example/v#{}", Uuid::new_v4().simple());
    let result = tokio::time::timeout(Duration::from_secs(25), async {
        let event = ProfileEmailVerificationRequested::new(
            Uuid::new_v4(),
            recipient.to_owned(),
            link.clone(),
        );
        if scenario.fixture.sqs().send_event(&event).await.is_err() {
            return false;
        }
        loop {
            let Ok(messages) = scenario.fixture.smtp().get_emails().await else {
                return false;
            };
            if !messages.is_empty() {
                return messages.len() == 1
                    && messages[0].subject == "Verify a saved AIForAll email address"
                    && messages[0].to.len() == 1
                    && messages[0].to[0].address == recipient
                    && messages[0].text.contains(&link);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    scenario
        .stop()
        .await
        .expect("join owned Telegraph background tasks");
    assert!(
        matches!(result, Ok(true)),
        "dedicated intent must deliver the configured link to the exact recipient"
    );
}

#[tokio::test]
#[serial]
async fn authenticator_notification_reaches_only_the_selected_recipient() {
    let scenario = SqsEventScenario::start()
        .await
        .expect("start isolated Telegraph event fixture");
    let recipient = "app-change@example.invalid";
    let result = tokio::time::timeout(Duration::from_secs(25), async {
        let event = AuthenticatorChanged::new(Uuid::new_v4(), recipient.to_owned());
        scenario
            .fixture
            .sqs()
            .send_event(&event)
            .await
            .map_err(|_| "publish")?;
        loop {
            let messages = scenario
                .fixture
                .smtp()
                .get_emails()
                .await
                .map_err(|_| "mail read")?;
            if let Some(message) = messages.first() {
                if messages.len() != 1
                    || message.to.len() != 1
                    || message.to[0].address != recipient
                {
                    return Err("recipient or message count");
                }
                if message.subject != "Your oodhive authenticator has changed" {
                    return Err("subject");
                }
                // MailHog exposes raw MIME parts, including quoted-printable
                // soft line breaks inside a sentence.
                for body in [&message.text, &message.html] {
                    let unfolded = body.replace("=\r\n", "").replace("=\n", "");
                    if !unfolded.contains("Two-factor authentication is still enabled") {
                        return Err("missing confirmation in MIME alternative");
                    }
                    if unfolded.contains("otpauth:") {
                        return Err("unexpected provisioning material");
                    }
                }
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    scenario.stop().await.expect("join owned Telegraph tasks");
    result
        .expect("authenticator notice delivery deadline")
        .expect("authenticator notice contract");
}
