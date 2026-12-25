//! Integration tests for `password_reset_requested` event processing.

mod common;

use aws_sdk_sqs::types::QueueAttributeName;
use chrono::{Duration, Utc};
use common::fixtures::sqs_scenario::SqsEventScenario;
use iam_configuration::{AppConfig, SecretStorage};
use iam_domain::port::ResetDeliveryAuthority;
use iam_events::{IamDomainEvent, PasswordResetRequestedEvent};
use iam_infra::reset_delivery::PostgresResetDeliveryAuthority;
use rustycog::{config::QueueConfig, events::DomainEvent};
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use serial_test::serial;
use std::{
    collections::HashSet,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use telegraph_domain::{
    entity::communication::{CommunicationRecipient, EmailCommunication},
    port::communication::{ResetDeliveryGate, ResetEmailOutcome},
    DomainError, EmailService, EventExtractor, TemplateService,
};
use telegraph_infra::{
    communication::email::{EmailAdapter, EmailConfig},
    event::{
        event_extractor_adapter::JsonEventExtractor, processors::reset_delivery::ResetEmailDelivery,
    },
    template::tera_service::TeraTemplateService,
};
use telegraph_setup::{
    runtime::{combine_results, shutdown_owned_runtime, OwnedTaskAbortGuard},
    TelegraphOutboundOverrides,
};
use tokio::time::{sleep, sleep_until, timeout, timeout_at, Duration as TokioDuration, Instant};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

const RESET_SUBJECT: &str = "Password Reset Requested";
const REPLAY_WITNESS_BUDGET: TokioDuration = TokioDuration::from_secs(45);
const COMPOSED_WITNESS_BUDGET: TokioDuration = TokioDuration::from_secs(120);

struct LocalAuthority(PostgresResetDeliveryAuthority);

#[async_trait::async_trait]
impl ResetDeliveryGate for LocalAuthority {
    async fn claim(&self, event: Uuid, attempt: Uuid) -> Result<bool, DomainError> {
        self.0
            .claim(event, attempt)
            .await
            .map_err(|_| DomainError::infrastructure_error("fixture claim failed"))
    }

    async fn complete(
        &self,
        event: Uuid,
        attempt: Uuid,
        outcome: ResetEmailOutcome,
    ) -> Result<bool, DomainError> {
        self.0
            .complete(event, attempt, outcome)
            .await
            .map_err(|_| DomainError::infrastructure_error("fixture completion failed"))
    }
}

async fn isolated_authority_db(
    fixture: &common::TelegraphTestFixture,
) -> anyhow::Result<(Arc<DatabaseConnection>, url::Url)> {
    use iammigration::MigratorTrait;

    let database = fixture
        .fixture
        .database
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing PostgreSQL fixture"))?;
    let db_name = format!("reset_{}", Uuid::new_v4().simple());
    database
        .connection
        .execute_unprepared(&format!("CREATE DATABASE {db_name}"))
        .await?;
    let mut url = url::Url::parse(&database.database_url)?;
    url.set_path(&db_name);
    let writer = Database::connect(url.as_str()).await?;
    iammigration::Migrator::up(&writer, None).await?;
    Ok((Arc::new(writer), url))
}

async fn start_reset_scenario(
) -> Result<(SqsEventScenario, Arc<DatabaseConnection>), Box<dyn std::error::Error>> {
    let (fixture, config) = SqsEventScenario::prepare().await?;
    let (db, _) = isolated_authority_db(&fixture).await?;
    let outbound = TelegraphOutboundOverrides {
        reset_delivery_gate: Some(Arc::new(LocalAuthority(
            PostgresResetDeliveryAuthority::new(db.clone()),
        ))),
    };
    let scenario = SqsEventScenario::activate(fixture, config, outbound).await?;
    Ok((scenario, db))
}

async fn register_reset(
    db: &DatabaseConnection,
    event: Uuid,
    address: &str,
    age_secs: i64,
) -> anyhow::Result<()> {
    let address = address.to_lowercase();
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO password_reset_email_cooldowns (normalized_email, last_issued_at)
         VALUES ($1, clock_timestamp() - interval '1 hour') ON CONFLICT DO NOTHING",
        [address.as_str().into()],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO password_reset_delivery_events (event_id, normalized_email, issued_at)
         VALUES ($1, $2, clock_timestamp() - $3::bigint * interval '1 second')",
        [event.into(), address.into(), age_secs.into()],
    ))
    .await?;
    Ok(())
}

#[tokio::test]
#[serial]
async fn a_lost_grant_fences_replays_and_stale_completions() {
    let (fixture, _) = SqsEventScenario::prepare()
        .await
        .expect("owned PostgreSQL fixture");
    let (db, _) = isolated_authority_db(&fixture).await.expect("IAM writer");
    let gate = PostgresResetDeliveryAuthority::new(db.clone());
    let address = "reset-expired-claim@example.test";
    let first = Uuid::new_v4();
    let other = Uuid::new_v4();
    register_reset(&db, first, address, 0)
        .await
        .expect("first intent");
    register_reset(&db, other, address, 0)
        .await
        .expect("other intent");
    let attempt = Uuid::new_v4();
    let competing = Uuid::new_v4();
    let (one, two) = tokio::join!(gate.claim(first, attempt), gate.claim(first, competing));
    let (one, two) = (one.expect("first claim"), two.expect("competing claim"));
    assert_ne!(one, two, "concurrent replay must grant exactly one attempt");
    let winner = if one { attempt } else { competing };
    assert!(!gate
        .claim(first, winner)
        .await
        .expect("repeat grant attempt"));
    assert!(!gate
        .claim(other, Uuid::new_v4())
        .await
        .expect("in-flight collision"));
    let window = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT EXTRACT(EPOCH FROM (delivery_available_at - clock_timestamp()))
            BETWEEN 145 AND 150 AS bounded
         FROM password_reset_email_cooldowns WHERE normalized_email = $1",
            [address.into()],
        ))
        .await
        .expect("read claim lease")
        .expect("recipient state");
    assert!(window
        .try_get::<bool>("", "bounded")
        .expect("bounded lease"));

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE password_reset_email_cooldowns
         SET delivery_available_at = clock_timestamp() - interval '1 millisecond'
         WHERE normalized_email = $1",
        [address.into()],
    ))
    .await
    .expect("backdate the orphan reservation");
    let fresh = Uuid::new_v4();
    let fresh_attempt = Uuid::new_v4();
    register_reset(&db, fresh, address, 0)
        .await
        .expect("fresh intent");
    assert!(gate.claim(fresh, fresh_attempt).await.expect("fresh claim"));
    assert!(!gate
        .complete(first, winner, ResetEmailOutcome::Unknown)
        .await
        .expect("stale completion"));
    assert!(!gate
        .claim(first, Uuid::new_v4())
        .await
        .expect("orphan replay"));
    let fence = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT active_attempt FROM password_reset_email_cooldowns WHERE normalized_email = $1",
            [address.into()],
        ))
        .await
        .expect("read fenced state")
        .expect("recipient state");
    assert_eq!(
        fence
            .try_get::<Uuid>("", "active_attempt")
            .expect("current attempt"),
        fresh_attempt
    );
}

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
        let event = IamDomainEvent::PasswordResetRequested(
            PasswordResetRequestedEvent::new(
                Uuid::new_v4(),
                address.to_owned(),
                token,
                Utc::now() + Duration::hours(1),
                &delivery_envelope::fixture_key().public_key(),
            )
            .expect("seal synthetic reset proof"),
        );
        let mut variables =
            JsonEventExtractor::with_delivery(vec![delivery_envelope::fixture_key().clone()], None)
                .expect("test receiver")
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
    assert!(text_body.contains(address) && has_reset_link(&text_body, token));
    let bytes = capture.0.lock().expect("capture lock").clone();
    let logs = std::str::from_utf8(&bytes).expect("UTF-8 logs");
    assert!(
        logs.contains("rendering email template"),
        "capture must see render logs"
    );
    assert!(!logs.contains(address), "reset recipient appeared in logs");
    assert!(!logs.contains(token), "reset token appeared in logs");
    assert!(
        !has_reset_link(logs, token),
        "encoded reset link appeared in logs"
    );
}

fn has_reset_link(body: &str, token: &str) -> bool {
    let decoded = body
        .replace("=\r\n", "")
        .replace("=3D", "=")
        .replace("&#x2F;", "/");
    decoded
        .split("/reset-password#")
        .skip(1)
        .filter_map(|suffix| {
            suffix
                .split(|ch: char| ch.is_whitespace() || ch == '"')
                .next()
        })
        .any(|fragment| {
            url::form_urlencoded::parse(fragment.as_bytes())
                .any(|(key, value)| key == "token" && value == token)
        })
}

#[tokio::test]
#[serial]
async fn test_password_reset_requested_event_sends_email() {
    let (scenario, db) = start_reset_scenario()
        .await
        .expect("Failed to start Telegraph SQS scenario");
    let fixture = &scenario.fixture;

    let test_event_publisher = fixture.sqs();
    let smtp_container = fixture.smtp();

    let user_id = Uuid::new_v4();
    let test_email = "reset.user@example.com";
    let event = IamDomainEvent::PasswordResetRequested(
        PasswordResetRequestedEvent::new(
            user_id,
            test_email.to_string(),
            "reset-token-abc",
            Utc::now() + Duration::hours(1),
            &delivery_envelope::fixture_key().public_key(),
        )
        .expect("seal synthetic reset proof"),
    );
    register_reset(&db, event.event_id(), test_email, 0)
        .await
        .expect("register reset intent");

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
    let (scenario, db) = start_reset_scenario()
        .await
        .expect("Telegraph replay fixture");
    let user_id = Uuid::new_v4();
    let recipient = format!("reset-replay-{}@example.test", user_id.simple());
    let event = |address: String, marker: &str| {
        IamDomainEvent::PasswordResetRequested(
            PasswordResetRequestedEvent::new(
                user_id,
                address,
                marker,
                Utc::now() + Duration::hours(1),
                &delivery_envelope::fixture_key().public_key(),
            )
            .expect("seal synthetic reset proof"),
        )
    };
    let first = event(recipient.clone(), "synthetic-replay-probe");
    let delayed = event(recipient.to_ascii_uppercase(), "synthetic-delayed-probe");
    let result = timeout(
        REPLAY_WITNESS_BUDGET,
        observe_replayed_reset(&scenario, &db, &first, &delayed, &recipient),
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
    db: &DatabaseConnection,
    first: &IamDomainEvent,
    delayed: &IamDomainEvent,
    recipient: &str,
) -> anyhow::Result<()> {
    let sqs = scenario.fixture.sqs();
    let smtp = scenario.fixture.smtp();
    register_reset(db, first.event_id(), recipient, 0).await?;
    register_reset(db, delayed.event_id(), &recipient.to_ascii_uppercase(), 10).await?;
    let receipt = sqs
        .send_event(first)
        .await
        .map_err(|_| anyhow::anyhow!("first publish failed"))?;
    while !smtp.has_email(RESET_SUBJECT, recipient).await {
        sleep(TokioDuration::from_millis(100)).await;
    }
    wait_for_queue_drain(scenario).await?;
    let accepted = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT active_attempt IS NULL AND
            EXTRACT(EPOCH FROM (delivery_available_at - clock_timestamp())) BETWEEN 50 AND 60
         AS cooled FROM password_reset_email_cooldowns WHERE normalized_email = $1",
            [recipient.into()],
        ))
        .await?;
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
    wait_for_queue_drain(scenario).await?;
    let receipts = smtp
        .get_emails()
        .await
        .map_err(|_| anyhow::anyhow!("SMTP sink read failed"))?;
    anyhow::ensure!(
        receipts.len() == 1,
        "SMTP accepted a replay or a colliding intent"
    );

    observe_fresh_reset_after_replay_window(
        scenario,
        db,
        first,
        delayed,
        recipient,
        &receipts[0].id,
    )
    .await
}

async fn observe_fresh_reset_after_replay_window(
    scenario: &SqsEventScenario,
    db: &DatabaseConnection,
    first: &IamDomainEvent,
    delayed: &IamDomainEvent,
    recipient: &str,
    first_receipt_id: &str,
) -> anyhow::Result<()> {
    let sqs = scenario.fixture.sqs();
    let smtp = scenario.fixture.smtp();
    let opened = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE password_reset_email_cooldowns
         SET delivery_available_at = clock_timestamp() - interval '1 second',
             discard_issued_before = clock_timestamp() - interval '1 second'
         WHERE normalized_email = $1 AND active_attempt IS NULL",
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
        "synthetic-fresh-probe",
        Utc::now() + Duration::hours(1),
        &delivery_envelope::fixture_key().public_key(),
    )?);
    register_reset(db, fresh.event_id(), recipient, 0).await?;
    sqs.send_event(delayed)
        .await
        .map_err(|_| anyhow::anyhow!("late delayed publish failed"))?;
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
                accepted.contains(first_receipt_id),
                "first acceptance was lost"
            );
            anyhow::ensure!(
                emails.iter().any(|message| message.id != first_receipt_id
                    && (has_reset_link(&message.text, "synthetic-fresh-probe")
                        || has_reset_link(&message.html, "synthetic-fresh-probe"))),
                "the new acceptance did not correspond to the fresh intent"
            );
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
    let (scenario, db) = start_reset_scenario().await.expect("Telegraph fixture");
    let result = timeout(REPLAY_WITNESS_BUDGET, observe_ambiguous_reset(db))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("ambiguous SMTP verification timed out")));
    let stopped = scenario.stop().await;
    telegraph_setup::runtime::combine_results(result, stopped)
        .expect("verify ambiguous reset and stop the fixture");
}

async fn observe_ambiguous_reset(db: Arc<DatabaseConnection>) -> anyhow::Result<()> {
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
    let delivery = ResetEmailDelivery::new(Some(Arc::new(LocalAuthority(
        PostgresResetDeliveryAuthority::new(db.clone()),
    ))));
    let initial = Uuid::new_v4();
    register_reset(&db, initial, &recipient, 0).await?;
    let (send, received) = tokio::join!(
        delivery.deliver(initial, &email, &sender),
        receive_smtp_data(&listener, None)
    );
    received?;
    send?;
    let window = || async {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT delivery_available_at::text AS anchor, active_attempt IS NULL AS finalized,
                    EXTRACT(EPOCH FROM (delivery_available_at - clock_timestamp())) BETWEEN 115 AND 120 AS paused
             FROM password_reset_email_cooldowns WHERE normalized_email = $1",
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
    delivery.deliver(initial, &email, &sender).await?;
    let delayed = Uuid::new_v4();
    register_reset(&db, delayed, &recipient, 10).await?;
    delivery.deliver(delayed, &email, &sender).await?;
    anyhow::ensure!(
        window().await?.0 == anchor,
        "interim requests extended the pause"
    );

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE password_reset_email_cooldowns
         SET delivery_available_at = clock_timestamp() - interval '1 second',
             discard_issued_before = clock_timestamp() - interval '1 second'
         WHERE normalized_email = $1",
        [recipient.as_str().into()],
    ))
    .await?;
    delivery.deliver(initial, &email, &sender).await?;
    delivery.deliver(delayed, &email, &sender).await?;
    let fresh = Uuid::new_v4();
    register_reset(&db, fresh, &recipient, 0).await?;
    let (send, received) = tokio::join!(
        delivery.deliver(fresh, &email, &sender),
        receive_smtp_data(&listener, Some("250 queued\r\n"))
    );
    received?;
    send?;
    observe_definite_smtp_rejections(&db, &listener, &delivery, &sender, email).await
}

async fn observe_definite_smtp_rejections(
    db: &DatabaseConnection,
    listener: &TcpListener,
    delivery: &ResetEmailDelivery,
    sender: &EmailService,
    email: EmailCommunication,
) -> anyhow::Result<()> {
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
    let retry_address = retry_email
        .recipient
        .email
        .as_deref()
        .expect("fixture address");
    register_reset(db, retry_event, retry_address, 0).await?;
    for attempt in 1..=3 {
        let (send, received) = tokio::join!(
            delivery.deliver(retry_event, &retry_email, sender),
            receive_smtp_data(listener, Some("451 try again later\r\n"))
        );
        received?;
        anyhow::ensure!(
            send.is_err() == (attempt < 3),
            "temporary rejection must be retryable only twice"
        );
    }
    delivery.deliver(retry_event, &retry_email, sender).await?;
    let permanent = Uuid::new_v4();
    register_reset(db, permanent, retry_address, 0).await?;
    let (send, received) = tokio::join!(
        delivery.deliver(permanent, &retry_email, sender),
        receive_smtp_data(listener, Some("550 rejected\r\n"))
    );
    received?;
    send?;
    delivery.deliver(permanent, &retry_email, sender).await?;
    anyhow::ensure!(
        timeout(TokioDuration::from_millis(250), listener.accept())
            .await
            .is_err(),
        "replayed terminal event reached SMTP"
    );
    Ok(())
}

#[tokio::test]
#[serial]
async fn iam_request_after_unknown_smtp_recovers_without_an_extra_issuance_minute() {
    let result = Box::pin(observe_composed_recovery()).await;
    result.expect("IAM issuance, standard SQS and Telegraph SMTP recovery");
}

struct ComposedIamConfig {
    iam: AppConfig,
    token_file: PathBuf,
    cert_file: PathBuf,
    certificate: String,
    _directory: tempfile::TempDir,
}

fn prepare_composed_iam(
    queue: &QueueConfig,
    writer: &url::Url,
) -> anyhow::Result<ComposedIamConfig> {
    let QueueConfig::Sqs(mut sqs) = queue.clone() else {
        anyhow::bail!("expected isolated standard SQS queue");
    };
    sqs.queues.clear();
    let mut iam: AppConfig = toml::from_str(include_str!("../../IAMRusty/config/test.toml"))
        .map_err(|_| anyhow::anyhow!("invalid IAM fixture configuration"))?;
    iam.delivery_public_key = Some(delivery_envelope::fixture_key().public_key().to_base64());
    let directory = tempfile::tempdir()?;
    let token_file = directory.path().join("capability");
    std::fs::write(
        &token_file,
        "isolated-reset-delivery-fixture-capability-01\n",
    )?;
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
    let cert_file = directory.path().join("iam.crt");
    let key_file = directory.path().join("iam.key");
    let certificate = cert.pem();
    std::fs::write(&cert_file, &certificate)?;
    std::fs::write(&key_file, key_pair.serialize_pem())?;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    "127.0.0.1".clone_into(&mut iam.server.host);
    iam.server.port = 0;
    iam.server.tls_enabled = true;
    iam.server.tls_port = 0;
    iam.server.tls_cert_path = cert_file.to_string_lossy().into_owned();
    iam.server.tls_key_path = key_file.to_string_lossy().into_owned();
    iam.jwt.secret = SecretStorage::PlainText {
        value: "isolated-test-fixture-hmac-key-for-reset-delivery-journey".to_owned(),
    };
    "isolated-test-oauth-state-reset-delivery-journey".clone_into(&mut iam.jwt.oauth_state_secret);
    iam.jwt.allowed_algorithms = vec!["HS256".to_owned()];
    iam.jwt.jwks_url = None;
    iam.jwt.workload = None;
    iam.auth
        .jwt
        .allowed_algorithms
        .clone_from(&iam.jwt.allowed_algorithms);
    iam.auth.jwt.jwks_url = None;
    iam.queue = QueueConfig::Sqs(sqs);
    writer
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("missing DB host"))?
        .clone_into(&mut iam.database.host);
    iam.database.port = writer
        .port()
        .ok_or_else(|| anyhow::anyhow!("missing DB port"))?;
    writer
        .path()
        .trim_start_matches('/')
        .clone_into(&mut iam.database.db);
    writer
        .username()
        .clone_into(&mut iam.database.creds.username);
    writer
        .password()
        .ok_or_else(|| anyhow::anyhow!("missing DB credential"))?
        .clone_into(&mut iam.database.creds.password);
    iam.reset_delivery_token_file = Some(token_file.clone());

    Ok(ComposedIamConfig {
        iam,
        token_file,
        cert_file,
        certificate,
        _directory: directory,
    })
}

async fn observe_composed_recovery() -> anyhow::Result<()> {
    let (fixture, mut telegraph) = SqsEventScenario::prepare()
        .await
        .map_err(|_| anyhow::anyhow!("prepare Telegraph fixtures"))?;
    let (db, writer) = isolated_authority_db(&fixture).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    "127.0.0.1".clone_into(&mut telegraph.communication.email.smtp.host);
    telegraph.communication.email.smtp.port = listener.local_addr()?.port();
    telegraph.communication.email.smtp.use_tls = false;
    let ComposedIamConfig {
        iam,
        token_file,
        cert_file,
        certificate,
        _directory,
    } = prepare_composed_iam(&telegraph.queue, &writer)?;
    let app = Box::pin(iam_setup::app::build_app_state(iam.clone(), None)).await?;
    let ingress_sources = Arc::new(Mutex::new(Vec::new()));
    let observed_sources = ingress_sources.clone();
    let router = axum::Router::new()
        .nest("/iam", app.router())
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                if request.uri().path().ends_with("/password/reset-request") {
                    if let Some(peer) = request
                        .extensions()
                        .get::<axum::extract::ConnectInfo<SocketAddr>>()
                    {
                        observed_sources
                            .lock()
                            .expect("ingress receipt lock")
                            .push(peer.0.ip());
                    }
                }
                next.run(request)
            },
        ));
    let mut http = rustycog::http::start_router_owned(router, iam.server).await?;
    let address = http
        .local_addrs()
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("IAM HTTP address unavailable"))?;
    let base_url = format!("https://{address}/iam");
    telegraph.reset_delivery = Some(telegraph_configuration::ResetDeliveryConfig {
        base_url: base_url.clone(),
        token_file: Some(token_file),
        ca_file: Some(cert_file),
        client_identity_file: None,
    });
    let mut tasks = app.start_background_tasks();
    let _abort = OwnedTaskAbortGuard::new(&tasks);
    let test = async {
        let scenario =
            SqsEventScenario::activate(fixture, telegraph, TelegraphOutboundOverrides::default())
                .await
                .map_err(|_| anyhow::anyhow!("start Telegraph consumer"))?;
        let result = timeout(
            COMPOSED_WITNESS_BUDGET,
            assert_composed_recovery(
                &scenario,
                &db,
                &base_url,
                &listener,
                &ingress_sources,
                certificate.as_bytes(),
            ),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("composed reset recovery timed out")));
        combine_results(result, scenario.stop().await)
    }
    .await;
    let stopped = shutdown_owned_runtime(&mut tasks, &mut http, app.stop_background_tasks()).await;
    combine_results(test, stopped.map(|_| ()))
}

async fn create_reset_account(
    db: &DatabaseConnection,
    user: Uuid,
    recipient: &str,
) -> anyhow::Result<()> {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO users (id, username, password_hash) VALUES ($1, $2, 'fixture-password-hash')",
        [user.into(), format!("reset-{}", user.simple()).into()],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO user_emails (id, user_id, email, is_primary, is_verified)
         VALUES ($1, $2, $3, true, true)",
        [Uuid::new_v4().into(), user.into(), recipient.into()],
    ))
    .await?;
    Ok(())
}

fn recovery_clients(
    ca_pem: &[u8],
    primary_ip: IpAddr,
    secondary_ip: IpAddr,
) -> anyhow::Result<(reqwest::Client, reqwest::Client)> {
    let ca = reqwest::Certificate::from_pem(ca_pem)?;
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .add_root_certificate(ca.clone())
        .local_address(primary_ip)
        .build()?;
    let second_client = reqwest::Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .add_root_certificate(ca)
        .local_address(secondary_ip)
        .build()?;
    Ok((client, second_client))
}

async fn assert_reset_claim_requires_capability(
    client: &reqwest::Client,
    base_url: &str,
) -> anyhow::Result<()> {
    let missing_capability = client
        .post(format!("{base_url}/internal/password-reset-delivery/claim"))
        .json(&serde_json::json!({"event_id": Uuid::new_v4(), "attempt_id": Uuid::new_v4()}))
        .send()
        .await?;
    anyhow::ensure!(
        missing_capability.status() == reqwest::StatusCode::FORBIDDEN,
        "IAM accepted an unauthenticated delivery claim"
    );
    Ok(())
}

async fn assert_composed_recovery(
    scenario: &SqsEventScenario,
    db: &DatabaseConnection,
    base_url: &str,
    listener: &TcpListener,
    ingress_sources: &Mutex<Vec<IpAddr>>,
    ca_pem: &[u8],
) -> anyhow::Result<()> {
    let user = Uuid::new_v4();
    let recipient = format!("reset-journey-{}@example.test", user.simple());
    create_reset_account(db, user, &recipient).await?;
    let primary_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let secondary_ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let (client, second_client) = recovery_clients(ca_pem, primary_ip, secondary_ip)?;
    assert_reset_claim_requires_capability(&client, base_url).await?;
    let reset = || post_reset(&client, base_url, &recipient);
    let (first, received) = tokio::join!(reset(), receive_smtp_data(listener, None));
    let ack = first?;
    received?;
    wait_for_queue_drain(scenario).await?;
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT active_attempt IS NULL AND
            EXTRACT(EPOCH FROM (delivery_available_at - clock_timestamp())) BETWEEN 115 AND 120 AS paused
         FROM password_reset_email_cooldowns WHERE normalized_email = $1",
        [recipient.as_str().into()],
    )).await?.ok_or_else(|| anyhow::anyhow!("missing delivery state"))?;
    anyhow::ensure!(
        row.try_get::<bool>("", "paused")?,
        "SMTP uncertainty was not durably recorded"
    );

    assert_interim_reset_preserves_window(db, user, &recipient, &client, base_url, &ack).await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE password_reset_email_cooldowns
         SET delivery_available_at = clock_timestamp() - interval '1 second',
             discard_issued_before = clock_timestamp() - interval '1 second'
         WHERE normalized_email = $1",
        [recipient.as_str().into()],
    ))
    .await?;
    ingress_sources
        .lock()
        .expect("ingress receipt lock")
        .clear();
    let (fresh, other, received) = tokio::join!(
        reset(),
        post_reset(&second_client, base_url, &recipient),
        receive_smtp_data(listener, Some("250 queued\r\n")),
    );
    anyhow::ensure!(
        fresh? == ack && other? == ack,
        "fresh acknowledgements differ"
    );
    let confirmation = received?;
    assert_ingress_sources(ingress_sources, primary_ip, secondary_ip)?;
    wait_for_queue_drain(scenario).await?;
    assert_distinct_reset_completed(db, user).await?;
    let confirmed_id = verify_smtp_receipt(db, user, &confirmation).await?;
    let silence_until = confirmation.observed_at + TokioDuration::from_secs(60);
    anyhow::ensure!(
        timeout_at(silence_until, listener.accept()).await.is_err(),
        "SMTP received a new submission inside the observed rolling minute"
    );

    sleep_until(confirmation.observed_at + TokioDuration::from_secs(62)).await;
    let (next, received) =
        tokio::join!(reset(), receive_smtp_data(listener, Some("250 queued\r\n")));
    anyhow::ensure!(
        next? == ack,
        "acknowledgement after confirmed pause differs"
    );
    let next = received?;
    wait_for_queue_drain(scenario).await?;
    let next_id = verify_smtp_receipt(db, user, &next).await?;
    anyhow::ensure!(
        next_id != confirmed_id,
        "late SMTP receipt was for the same event"
    );
    anyhow::ensure!(
        next.observed_at.duration_since(confirmation.observed_at) >= TokioDuration::from_secs(60),
        "SMTP accepted two submissions less than one minute apart"
    );
    anyhow::ensure!(
        timeout(TokioDuration::from_millis(250), listener.accept())
            .await
            .is_err(),
        "unexpected extra SMTP submission after the acceptance window"
    );
    Ok(())
}

async fn assert_interim_reset_preserves_window(
    db: &DatabaseConnection,
    user: Uuid,
    recipient: &str,
    client: &reqwest::Client,
    base_url: &str,
    ack: &str,
) -> anyhow::Result<()> {
    // Move the writer's test state near the boundary without waiting two minutes.
    let old = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE password_reset_email_cooldowns
         SET last_issued_at = clock_timestamp() - interval '119 seconds',
             delivery_available_at = clock_timestamp() + interval '1 second'
         WHERE normalized_email = $1
         RETURNING last_issued_at::text AS issued, delivery_available_at::text AS delivery",
            [recipient.into()],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing arranged recovery window"))?;
    anyhow::ensure!(
        post_reset(client, base_url, recipient).await? == ack,
        "interim acknowledgement differs"
    );
    let after = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT clock_timestamp() < delivery_available_at AS before_boundary,
                last_issued_at::text = $2 AND delivery_available_at::text = $3 AS unchanged,
                (SELECT COUNT(*) FROM password_reset_tokens WHERE user_id = $4) AS tokens,
                (SELECT COUNT(*) FROM rustycog_outbox_events
                 WHERE aggregate_id = $4 AND event_type = 'password_reset_requested') AS intents
         FROM password_reset_email_cooldowns WHERE normalized_email = $1",
            [
                recipient.into(),
                old.try_get::<String>("", "issued")?.into(),
                old.try_get::<String>("", "delivery")?.into(),
                user.into(),
            ],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing interim state"))?;
    anyhow::ensure!(
        after.try_get::<bool>("", "before_boundary")?,
        "interim probe missed the boundary"
    );
    anyhow::ensure!(
        after.try_get::<bool>("", "unchanged")?
            && after.try_get::<i64>("", "tokens")? == 1
            && after.try_get::<i64>("", "intents")? == 1,
        "interim request modified reset issuance or recovery"
    );
    Ok(())
}

fn assert_ingress_sources(
    ingress_sources: &Mutex<Vec<IpAddr>>,
    primary_ip: IpAddr,
    secondary_ip: IpAddr,
) -> anyhow::Result<()> {
    let observed = ingress_sources.lock().expect("ingress receipt lock");
    let both_sources = observed.as_slice().len() == 2
        && observed.contains(&primary_ip)
        && observed.contains(&secondary_ip);
    drop(observed);
    anyhow::ensure!(
        both_sources,
        "the ingress did not see both transport sources"
    );
    Ok(())
}

async fn assert_distinct_reset_completed(
    db: &DatabaseConnection,
    user: Uuid,
) -> anyhow::Result<()> {
    let accepted = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS completed FROM rustycog_outbox_events o
         JOIN password_reset_delivery_events e USING (event_id)
         JOIN password_reset_email_cooldowns c USING (normalized_email)
         WHERE o.aggregate_id = $1 AND o.event_type = 'password_reset_requested'
           AND e.attempts = 1 AND e.active_attempt IS NULL AND NOT e.retryable
           AND c.active_attempt IS NULL
           AND EXTRACT(EPOCH FROM (c.delivery_available_at - clock_timestamp())) BETWEEN 50 AND 60",
            [user.into()],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing final reset state"))?;
    anyhow::ensure!(
        accepted.try_get::<i64>("", "completed")? == 2,
        "fresh reset did not complete a distinct SMTP attempt"
    );
    Ok(())
}

async fn post_reset(
    client: &reqwest::Client,
    base_url: &str,
    recipient: &str,
) -> anyhow::Result<String> {
    let response = client
        .post(format!("{base_url}/api/auth/password/reset-request"))
        .json(&serde_json::json!({"email": recipient}))
        .send()
        .await?;
    anyhow::ensure!(
        response.status() == reqwest::StatusCode::OK,
        "reset acknowledgement failed"
    );
    Ok(response.text().await?)
}

async fn verify_smtp_receipt(
    db: &DatabaseConnection,
    user: Uuid,
    receipt: &SmtpReceipt,
) -> anyhow::Result<Uuid> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT o.event_id, o.payload_json
         FROM rustycog_outbox_events o
         JOIN password_reset_delivery_events e USING (event_id)
         WHERE o.aggregate_id = $1 AND o.status = 'published'
         ORDER BY e.issued_at DESC LIMIT 1",
            [user.into()],
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing published reset intent"))?;
    let payload: serde_json::Value = row.try_get("", "payload_json")?;
    let token =
        delivery_envelope::open_fixture(&payload, delivery_envelope::Purpose::PasswordReset)?;
    anyhow::ensure!(!payload.to_string().contains(token.as_str()));
    anyhow::ensure!(
        !token.is_empty() && has_reset_link(&receipt.message, &token),
        "SMTP receipt does not match the newest published reset event"
    );
    let event_id = row.try_get::<Uuid>("", "event_id")?;
    tracing::info!(%event_id, smtp_accepted_at = %receipt.wall_clock, "Correlated SMTP acceptance witness");
    Ok(event_id)
}

struct SmtpReceipt {
    observed_at: Instant,
    wall_clock: chrono::DateTime<Utc>,
    message: String,
}

async fn receive_smtp_data(
    listener: &TcpListener,
    final_reply: Option<&str>,
) -> anyhow::Result<SmtpReceipt> {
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
    let mut message = String::new();
    loop {
        line.clear();
        anyhow::ensure!(
            stream.read_line(&mut line).await? != 0,
            "incomplete SMTP submission"
        );
        if line == ".\r\n" {
            break;
        }
        message.push_str(&line);
    }
    if let Some(reply) = final_reply {
        stream.write_all(reply.as_bytes()).await?;
    }
    Ok(SmtpReceipt {
        observed_at: Instant::now(),
        wall_clock: Utc::now(),
        message,
    })
}
