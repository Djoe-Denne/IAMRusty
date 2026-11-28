//! Integration tests for `password_reset_requested` event processing.

mod common;

use chrono::{Duration, Utc};
use common::fixtures::sqs_scenario::SqsEventScenario;
use iam_events::{IamDomainEvent, PasswordResetRequestedEvent};
use serial_test::serial;
use std::collections::HashSet;
use tokio::time::{sleep, timeout, Duration as TokioDuration};
use uuid::Uuid;

const RESET_SUBJECT: &str = "Password Reset Requested";
const REPLAY_WITNESS_BUDGET: TokioDuration = TokioDuration::from_secs(45);

#[tokio::test]
#[serial]
async fn test_password_reset_requested_event_sends_email() {
    let scenario = SqsEventScenario::start()
        .await
        .expect("Failed to start Telegraph SQS scenario");
    let fixture = &scenario.fixture;

    let test_event_publisher = fixture.sqs();
    let smtp_container = fixture.smtp();

    let user_id = Uuid::new_v4();
    let test_email = "reset.user@example.com";
    let event = IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
        user_id,
        test_email.to_string(),
        "reset-token-abc".to_string(),
        Utc::now() + Duration::hours(1),
    ));

    test_event_publisher
        .send_event(&event)
        .await
        .expect("event should be published");

    let mut has_email = false;
    for _ in 0..25 {
        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        if smtp_container
            .has_email("Password Reset Requested", test_email)
            .await
        {
            has_email = true;
            break;
        }
    }

    assert!(
        has_email,
        "password reset email should have been sent to the user"
    );
    assert_eq!(
        smtp_container.email_count().await,
        1,
        "exactly one email should have been sent"
    );
    scenario.stop().await.unwrap();
}

/// Diagnostic only: success means a counterexample to send deduplication was witnessed.
/// Two standard-queue envelopes carry the same domain event, as after a broker retry.
/// The entire witness fits inside a single minute. This does not simulate an
/// actual lost acknowledgement or test IAM issuance.
#[tokio::test]
#[serial]
#[ignore = "opt-in boundary diagnostic; success witnesses duplicate SMTP acceptance"]
async fn reset_event_replay_can_reach_smtp_twice() {
    let scenario = SqsEventScenario::start()
        .await
        .expect("Telegraph replay fixture");
    let user_id = Uuid::new_v4();
    let recipient = format!("reset-replay-{}@example.test", user_id.simple());
    let event = IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
        user_id,
        recipient.clone(),
        "synthetic-replay-probe".to_owned(),
        Utc::now() + Duration::hours(1),
    ));
    let result = timeout(
        REPLAY_WITNESS_BUDGET,
        observe_replayed_reset(&scenario, &event, &recipient),
    )
    .await
    .unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "inconclusive: two distinct SMTP acceptances were not witnessed within 45 seconds"
        ))
    });
    let stopped = scenario.stop().await;
    telegraph_setup::runtime::combine_results(result, stopped)
        .expect("replay diagnostic must witness two accepts and shut down the fixture");
}

async fn observe_replayed_reset(
    scenario: &SqsEventScenario,
    event: &IamDomainEvent,
    recipient: &str,
) -> anyhow::Result<()> {
    let sqs = scenario.fixture.sqs();
    let smtp = scenario.fixture.smtp();
    let mut first_broker_id: Option<String> = None;
    let mut first_acceptances = HashSet::new();

    for expected in 1..=2 {
        let id = sqs
            .send_event(event)
            .await
            .map_err(|_| anyhow::anyhow!("standard-queue submission failed"))?;
        anyhow::ensure!(!id.is_empty() && id != "unknown", "missing broker receipt");
        if let Some(first) = &first_broker_id {
            anyhow::ensure!(*first != id, "replay requires a second broker envelope");
        } else {
            first_broker_id = Some(id);
        }
        loop {
            let emails = smtp
                .get_emails()
                .await
                .map_err(|_| anyhow::anyhow!("SMTP sink read failed"))?;
            let accepted: HashSet<_> = emails
                .into_iter()
                .filter(|message| {
                    message.subject == RESET_SUBJECT
                        && message.to.iter().any(|to| to.address == recipient)
                })
                .map(|message| message.id)
                .collect();
            anyhow::ensure!(
                !accepted.contains("") && !accepted.contains("unknown"),
                "SMTP sink record has no identity"
            );
            anyhow::ensure!(
                first_acceptances.is_subset(&accepted),
                "the sink no longer returns the first acceptance; the replay is inconclusive"
            );
            anyhow::ensure!(
                accepted.len() <= expected,
                "extra SMTP acceptance already observed before the replay witness completed"
            );
            if accepted.len() == expected {
                first_acceptances = accepted;
                break;
            }
            sleep(TokioDuration::from_millis(100)).await;
        }
    }
    Ok(())
}
