//! Integration tests for `password_reset_requested` event processing.

mod common;

use aws_sdk_sqs::types::QueueAttributeName;
use chrono::{Duration, Utc};
use common::fixtures::sqs_scenario::SqsEventScenario;
use iam_events::{IamDomainEvent, PasswordResetRequestedEvent};
use rustycog::events::DomainEvent;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serial_test::serial;
use std::{
    collections::HashSet,
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
};
use telegraph_domain::{
    entity::communication::{CommunicationRecipient, EmailCommunication},
    EmailService, EventExtractor, TemplateService,
};
use telegraph_infra::{
    communication::email::{EmailAdapter, EmailConfig},
    event::{
        event_extractor_adapter::JsonEventExtractor, processors::reset_delivery::ResetEmailDelivery,
    },
    template::tera_service::TeraTemplateService,
};
use tokio::time::{sleep, timeout, Duration as TokioDuration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

const RESET_SUBJECT: &str = "Password Reset Requested";
const REPLAY_WITNESS_BUDGET: TokioDuration = TokioDuration::from_secs(45);

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("capture lock")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn reset_email_template_does_not_log_the_recipient_or_token() {
    use telegraph_configuration::TemplateConfig;
    use telegraph_domain::{CommunicationMode, RenderedTemplate};

    let address = "private-reset-sentinel@example.test";
    let token = "private-reset-token-sentinel";
    let capture = LogCapture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();

    let rendered = async {
        let event = IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
            Uuid::new_v4(),
            address.to_owned(),
            token.to_owned(),
            Utc::now() + Duration::hours(1),
        ));
        let mut variables = JsonEventExtractor::new()
            .extract_variables(&event)
            .await
            .expect("extract reset communication variables");
        variables.insert("subject".to_owned(), RESET_SUBJECT.to_owned());
        let template_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/templates");
        let service = TeraTemplateService::new(TemplateConfig {
            template_dir: template_dir.to_string_lossy().into_owned(),
            ..TemplateConfig::default()
        })
        .expect("load real reset template");
        service
            .render_template(
                "password_reset_requested",
                &CommunicationMode::Email,
                &variables,
            )
            .await
            .expect("render real reset template")
    }
    .with_subscriber(subscriber)
    .await;

    let RenderedTemplate::Email { text_body, .. } = rendered else {
        panic!("expected reset email");
    };
    assert!(text_body.contains(address) && text_body.contains(token));
    let bytes = capture.0.lock().expect("capture lock");
    let logs = std::str::from_utf8(&bytes).expect("UTF-8 logs");
    assert!(
        logs.contains("rendering email template"),
        "capture must see render logs"
    );
    assert!(!logs.contains(address), "reset recipient appeared in logs");
    assert!(!logs.contains(token), "reset token appeared in logs");
}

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

#[tokio::test]
#[serial]
async fn reset_replays_and_delayed_intents_do_not_send_again() {
    let scenario = SqsEventScenario::start()
        .await
        .expect("Telegraph replay fixture");
    let user_id = Uuid::new_v4();
    let recipient = format!("reset-replay-{}@example.test", user_id.simple());
    let event = |address: String, marker: &str| {
        IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
            user_id,
            address,
            marker.to_owned(),
            Utc::now() + Duration::hours(1),
        ))
    };
    let first = event(recipient.clone(), "synthetic-replay-probe");
    let delayed = event(recipient.to_ascii_uppercase(), "synthetic-delayed-probe");
    let result = timeout(
        REPLAY_WITNESS_BUDGET,
        observe_replayed_reset(&scenario, &first, &delayed, &recipient),
    )
    .await
    .unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "reset replay scenario did not complete within its observation budget"
        ))
    });
    let stopped = scenario.stop().await;
    telegraph_setup::runtime::combine_results(result, stopped)
        .expect("verify SMTP admission and shut down the fixture");
}

async fn observe_replayed_reset(
    scenario: &SqsEventScenario,
    first: &IamDomainEvent,
    delayed: &IamDomainEvent,
    recipient: &str,
) -> anyhow::Result<()> {
    let sqs = scenario.fixture.sqs();
    let smtp = scenario.fixture.smtp();
    let db = scenario.fixture.db();
    let receipt = sqs
        .send_event(first)
        .await
        .map_err(|_| anyhow::anyhow!("first publish failed"))?;
    while !smtp.has_email(RESET_SUBJECT, recipient).await {
        sleep(TokioDuration::from_millis(100)).await;
    }
    wait_for_queue_drain(scenario).await?;
    let accepted = db.query_one(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT active_attempt IS NULL AND available_at > clock_timestamp() + interval '50 seconds'
         AS cooled FROM password_reset_delivery_recipients WHERE recipient = $1",
        [recipient.into()],
    )).await?;
    anyhow::ensure!(
        accepted.is_some_and(|row| row.try_get::<bool>("", "cooled").is_ok_and(|value| value)),
        "first SMTP acceptance did not finalize the minute window"
    );
    let duplicate = sqs
        .send_event(first)
        .await
        .map_err(|_| anyhow::anyhow!("replay publish failed"))?;
    anyhow::ensure!(
        !receipt.is_empty() && !duplicate.is_empty() && receipt != duplicate,
        "replay requires a second broker envelope"
    );
    sqs.send_event(delayed)
        .await
        .map_err(|_| anyhow::anyhow!("delayed publish failed"))?;
    // The SQL row establishes that the contender reached the send gate;
    // a quiet or unhealthy broker cannot manufacture a passing result.
    loop {
        let row = db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 AS observed FROM password_reset_delivery_events WHERE event_id = $1",
                [delayed.event_id().into()],
            ))
            .await?;
        if row.is_some() {
            break;
        }
        sleep(TokioDuration::from_millis(100)).await;
    }
    wait_for_queue_drain(scenario).await?;
    let receipts = smtp
        .get_emails()
        .await
        .map_err(|_| anyhow::anyhow!("SMTP sink read failed"))?;
    anyhow::ensure!(
        receipts.len() == 1,
        "SMTP accepted a replay or a colliding intent"
    );

    let opened = db
        .execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE password_reset_delivery_recipients
         SET available_at = clock_timestamp() - interval '1 second',
             discard_issued_before = clock_timestamp() - interval '1 second'
         WHERE recipient = $1 AND active_attempt IS NULL",
            [recipient.into()],
        ))
        .await?;
    anyhow::ensure!(
        opened.rows_affected() == 1,
        "first acceptance was not finalized"
    );
    // A replay must remain terminal beyond the recipient window.
    sqs.send_event(first)
        .await
        .map_err(|_| anyhow::anyhow!("late replay publish failed"))?;
    let fresh = IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
        Uuid::new_v4(),
        recipient.to_owned(),
        "synthetic-fresh-probe".to_owned(),
        Utc::now() + Duration::hours(1),
    ));
    sqs.send_event(&fresh)
        .await
        .map_err(|_| anyhow::anyhow!("fresh publish failed"))?;
    loop {
        let emails = smtp
            .get_emails()
            .await
            .map_err(|_| anyhow::anyhow!("SMTP sink read failed"))?;
        let accepted: HashSet<_> = emails.iter().map(|message| message.id.as_str()).collect();
        anyhow::ensure!(accepted.len() <= 2, "extra SMTP acceptance after reopening");
        if accepted.len() == 2 {
            anyhow::ensure!(
                accepted.contains(receipts[0].id.as_str()),
                "first acceptance was lost"
            );
            anyhow::ensure!(
                emails.iter().any(|message| message.id != receipts[0].id
                    && (message.text.contains("synthetic-fresh-probe")
                        || message.html.contains("synthetic-fresh-probe"))),
                "the new acceptance did not correspond to the fresh intent"
            );
            let row = db
                .query_one(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT 1 AS observed FROM password_reset_delivery_events WHERE event_id = $1",
                    [fresh.event_id().into()],
                ))
                .await?;
            anyhow::ensure!(row.is_some(), "fresh event was not processed");
            break;
        }
        sleep(TokioDuration::from_millis(100)).await;
    }
    wait_for_queue_drain(scenario).await?;
    let final_receipts = smtp
        .get_emails()
        .await
        .map_err(|_| anyhow::anyhow!("SMTP sink read failed"))?;
    anyhow::ensure!(
        final_receipts.len() == 2,
        "unexpected acceptance after queue drain"
    );
    Ok(())
}

async fn wait_for_queue_drain(scenario: &SqsEventScenario) -> anyhow::Result<()> {
    let sqs = scenario.fixture.sqs();
    let visible = QueueAttributeName::ApproximateNumberOfMessages;
    let in_flight = QueueAttributeName::ApproximateNumberOfMessagesNotVisible;
    loop {
        let response = sqs
            .client
            .get_queue_attributes()
            .queue_url(&sqs.queue_url)
            .attribute_names(visible.clone())
            .attribute_names(in_flight.clone())
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("cannot observe isolated queue"))?;
        if response.attributes().is_some_and(|attributes| {
            [&visible, &in_flight]
                .into_iter()
                .all(|key| attributes.get(key).is_some_and(|count| count == "0"))
        }) {
            return Ok(());
        }
        sleep(TokioDuration::from_millis(100)).await;
    }
}

#[tokio::test]
#[serial]
async fn reset_with_lost_final_smtp_reply_never_replays_and_a_fresh_request_can_send() {
    let scenario = SqsEventScenario::start().await.expect("Telegraph fixture");
    let result = timeout(REPLAY_WITNESS_BUDGET, observe_ambiguous_reset(&scenario))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("ambiguous SMTP verification timed out")));
    let stopped = scenario.stop().await;
    telegraph_setup::runtime::combine_results(result, stopped)
        .expect("verify ambiguous reset and stop the fixture");
}

async fn observe_ambiguous_reset(scenario: &SqsEventScenario) -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let sender = EmailService::new(Arc::new(EmailAdapter::new(EmailConfig {
        smtp_host: "127.0.0.1".to_owned(),
        smtp_port: port,
        use_tls: false,
        ..EmailConfig::default()
    })?));
    let recipient = format!("reset-ambiguous-{}@example.test", Uuid::new_v4().simple());
    let email = EmailCommunication {
        recipient: CommunicationRecipient {
            user_id: None,
            email: Some(recipient.clone()),
        },
        subject: RESET_SUBJECT.to_owned(),
        text_body: "Fixture reset email".to_owned(),
        html_body: None,
    };
    let db = scenario.fixture.db();
    let delivery = ResetEmailDelivery::new(db.clone());
    let initial = Uuid::new_v4();
    let initial_issued_at = Utc::now();
    let (send, received) = tokio::join!(
        delivery.deliver(initial, initial_issued_at, &email, &sender),
        receive_smtp_data(&listener, None)
    );
    received?;
    send?;

    let window = || async {
        let row = db
            .query_one(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT available_at::text AS anchor, active_attempt IS NULL AS finalized,
                    EXTRACT(EPOCH FROM (available_at - clock_timestamp())) > 115 AS paused
             FROM password_reset_delivery_recipients WHERE recipient = $1",
                [recipient.as_str().into()],
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing recipient window"))?;
        Ok::<_, anyhow::Error>((
            row.try_get::<String>("", "anchor")?,
            row.try_get::<bool>("", "finalized")?,
            row.try_get::<bool>("", "paused")?,
        ))
    };
    let (anchor, finalized, paused) = window().await?;
    anyhow::ensure!(
        finalized && paused,
        "unknown outcome must record the two-minute pause"
    );
    delivery
        .deliver(initial, initial_issued_at, &email, &sender)
        .await?;
    delivery
        .deliver(Uuid::new_v4(), Utc::now(), &email, &sender)
        .await?;
    anyhow::ensure!(
        window().await?.0 == anchor,
        "interim requests extended the pause"
    );

    db.execute(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE password_reset_delivery_recipients
         SET available_at = clock_timestamp() - interval '1 second',
             discard_issued_before = clock_timestamp() - interval '1 second'
         WHERE recipient = $1",
        [recipient.into()],
    ))
    .await?;
    delivery
        .deliver(initial, initial_issued_at, &email, &sender)
        .await?;
    delivery
        .deliver(
            Uuid::new_v4(),
            Utc::now() - Duration::seconds(2),
            &email,
            &sender,
        )
        .await?;
    let (send, received) = tokio::join!(
        delivery.deliver(Uuid::new_v4(), Utc::now(), &email, &sender),
        receive_smtp_data(&listener, Some("250 queued\r\n"))
    );
    received?;
    send?;
    // A definite 451 in the same SMTP phase is retryable rather than
    // ambiguous. The same event may send once the relay recovers.
    let retry_email = EmailCommunication {
        recipient: CommunicationRecipient {
            user_id: None,
            email: Some(format!(
                "reset-retry-{}@example.test",
                Uuid::new_v4().simple()
            )),
        },
        ..email
    };
    let retry_event = Uuid::new_v4();
    let retry_issued_at = Utc::now();
    let (send, received) = tokio::join!(
        delivery.deliver(retry_event, retry_issued_at, &retry_email, &sender),
        receive_smtp_data(&listener, Some("451 try again later\r\n"))
    );
    received?;
    anyhow::ensure!(
        send.is_err(),
        "definite temporary rejection must allow retry"
    );
    let (send, received) = tokio::join!(
        delivery.deliver(retry_event, retry_issued_at, &retry_email, &sender),
        receive_smtp_data(&listener, Some("250 queued\r\n"))
    );
    received?;
    send?;
    Ok(())
}

async fn receive_smtp_data(
    listener: &TcpListener,
    final_reply: Option<&str>,
) -> anyhow::Result<()> {
    let (connection, _) = listener.accept().await?;
    let mut stream = BufReader::new(connection);
    stream.write_all(b"220 local SMTP fixture\r\n").await?;
    let mut line = String::new();
    for (command, reply) in [
        ("EHLO", "250 local fixture\r\n"),
        ("MAIL FROM:", "250 sender ok\r\n"),
        ("RCPT TO:", "250 recipient ok\r\n"),
        ("DATA", "354 send message\r\n"),
    ] {
        line.clear();
        anyhow::ensure!(
            stream.read_line(&mut line).await? != 0 && line.starts_with(command),
            "unexpected SMTP dialogue"
        );
        stream.write_all(reply.as_bytes()).await?;
    }
    loop {
        line.clear();
        anyhow::ensure!(
            stream.read_line(&mut line).await? != 0,
            "incomplete SMTP submission"
        );
        if line == ".\r\n" {
            break;
        }
    }
    if let Some(reply) = final_reply {
        stream.write_all(reply.as_bytes()).await?;
    }
    Ok(())
}
