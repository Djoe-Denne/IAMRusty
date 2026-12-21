//! Exercise only the dedicated event-to-SMTP boundary; do not open the link.

mod common;

use std::time::Duration;

use common::fixtures::sqs_scenario::SqsEventScenario;
use iam_events::{AuthenticatorChanged, ProfileEmailVerificationRequested};
use serial_test::serial;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn invitation_event_targets_the_mailbox_and_never_uses_an_organization_as_a_user() {
    use hive_events::{HiveDomainEvent, InvitationCreatedEvent, InvitationCreatedEventData};

    let scenario = SqsEventScenario::start()
        .await
        .expect("isolated Telegraph fixture");
    let recipient = "invited.account@example.test";
    let raw = "f".repeat(64);
    let event = HiveDomainEvent::InvitationCreated(
        InvitationCreatedEvent::new(
            InvitationCreatedEventData {
                organization_id: Uuid::new_v4(),
                organization_name: "Synthetic invitations".into(),
                invitation_id: Uuid::new_v4(),
                email: recipient.into(),
                roles: vec![],
                invited_by_user_id: Uuid::new_v4(),
                expires_at: chrono::Utc::now() + chrono::Duration::days(7),
            },
            &raw,
            &delivery_envelope::fixture_key().public_key(),
        )
        .expect("seal invitation"),
    );
    let observed = tokio::time::timeout(Duration::from_secs(25), async {
        if scenario.fixture.sqs().send_event(&event).await.is_err() {
            return false;
        }
        loop {
            let Ok(messages) = scenario.fixture.smtp().get_emails().await else {
                return false;
            };
            if let Some(message) = messages.first() {
                let text = message
                    .text
                    .replace("=\r\n", "")
                    .replace("=\n", "")
                    .replace("=3D", "=");
                return messages.len() == 1
                    && message.to.len() == 1
                    && message.to[0].address == recipient
                    && text.contains(&format!("https://web.example.test/invitations#token={raw}"));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    scenario.stop().await.expect("stop owned tasks");
    assert!(
        matches!(observed, Ok(true)),
        "expected one invitation in the selected mailbox"
    );
}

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
            &link,
            chrono::Utc::now() + chrono::Duration::hours(24),
            &delivery_envelope::fixture_key().public_key(),
        )
        .expect("seal test delivery");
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
