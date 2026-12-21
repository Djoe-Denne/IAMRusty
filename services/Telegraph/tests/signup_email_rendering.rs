//! STORY-001 and STORY-003: actual event extraction, Tera renderer and IAM email templates.
//! In-process proof only; no SMTP, queue, database or local runtime.
use anyhow::{ensure, Context as _};
use delivery_envelope::fixture_key;
use iam_events::{IamDomainEvent, PasswordResetRequestedEvent, UserSignedUpEvent};
use rustycog::events::DomainEvent;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
};
use telegraph_configuration::TemplateConfig;
use telegraph_domain::{CommunicationMode, EventExtractor, RenderedTemplate, TemplateService};
use telegraph_infra::{
    event::event_extractor_adapter::JsonEventExtractor, template::tera_service::TeraTemplateService,
};
use tracing::instrument::WithSubscriber;
use url::Url;
use uuid::Uuid;

const EMAIL: &str = "signup+fixture@example.invalid";
const TOKEN: &str = "synthetic-signup-token+42/=";

fn extractor() -> anyhow::Result<JsonEventExtractor> {
    Ok(JsonEventExtractor::with_delivery(
        vec![fixture_key().clone()],
        Some("https://web.example.test/invitations"),
    )?)
}

fn invitation() -> anyhow::Result<hive_events::HiveDomainEvent> {
    use hive_events::{HiveDomainEvent, InvitationCreatedEvent, InvitationCreatedEventData};

    Ok(HiveDomainEvent::InvitationCreated(
        InvitationCreatedEvent::new(
            InvitationCreatedEventData {
                organization_id: Uuid::new_v4(),
                organization_name: "Synthetic workspace".into(),
                invitation_id: Uuid::new_v4(),
                email: EMAIL.into(),
                roles: vec![],
                invited_by_user_id: Uuid::new_v4(),
                expires_at: chrono::Utc::now() + chrono::Duration::days(7),
            },
            &"a".repeat(64),
            &fixture_key().public_key(),
        )?,
    ))
}

#[tokio::test]
#[serial_test::serial]
async fn invitation_delivers_only_to_the_bound_mailbox_in_text_and_html() -> anyhow::Result<()> {
    use telegraph_application::ProcessEventCommand;
    use telegraph_domain::{CommunicationFactory, EventContext};

    let event = invitation()?;
    let encoded = event.to_json()?;
    ensure!(!encoded.contains(&"a".repeat(64)) && !encoded.contains("invitation_token"));
    ensure!(JsonEventExtractor::new()
        .extract_variables(&event)
        .await
        .is_err());
    let mut changed = event.clone();
    if let hive_events::HiveDomainEvent::InvitationCreated(e) = &mut changed {
        e.email = "other@example.test".into();
    }
    ensure!(extractor()?.extract_variables(&changed).await.is_err());
    let command = ProcessEventCommand::new(Arc::new(event));
    ensure!(command.user_id().is_none());
    let mut context: EventContext = command.into();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
    let templates = TeraTemplateService::new(TemplateConfig {
        template_dir: root.join("templates").to_string_lossy().into_owned(),
        ..TemplateConfig::default()
    })?;
    let factory = CommunicationFactory::new(
        Arc::new(templates),
        Arc::new(extractor()?),
        root.join("communication_descriptor"),
    );
    let mail = factory.build_email_communication(&context).await?;
    ensure!(mail.recipient.email.as_deref() == Some(EMAIL));
    let expected = format!(
        "https://web.example.test/invitations#token={}",
        "a".repeat(64)
    );
    ensure!(text_links(&mail.text_body) == [expected.as_str()]);
    ensure!(html_links(&mail.html_body.context("HTML")?)? == [expected]);
    ensure!(factory
        .build_notification_communication(&context)
        .await
        .is_err());
    context.recipient.email = Some("other@example.test".into());
    ensure!(factory.build_email_communication(&context).await.is_err());
    Ok(())
}

#[tokio::test]
async fn receiver_rotation_retains_only_the_configured_keys_and_requires_a_safe_page() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use delivery_envelope::OpeningKey;

    let current = OpeningKey::from_base64(&URL_SAFE_NO_PAD.encode([7_u8; 32])).unwrap();
    let event = invitation().unwrap();
    let page = Some("https://web.example.test/invitations");
    let unknown = JsonEventExtractor::with_delivery(vec![current.clone()], page).unwrap();
    assert!(unknown.extract_variables(&event).await.is_err());
    let retained =
        JsonEventExtractor::with_delivery(vec![current, fixture_key().clone()], page).unwrap();
    assert!(retained.extract_variables(&event).await.is_ok());
    let missing_page =
        JsonEventExtractor::with_delivery(vec![fixture_key().clone()], None).unwrap();
    assert!(missing_page.extract_variables(&event).await.is_err());
    for rejected in [
        "http://web.example.test/invitations",
        "https://@web.example.test/invitations",
        "https://web.example.test/invitations?next=extra",
        "https://web.example.test/invitations#extra",
        "https://web.example.test\\invitations",
    ] {
        assert!(JsonEventExtractor::with_delivery(Vec::new(), Some(rejected)).is_err());
    }
}

async fn render_signup() -> anyhow::Result<(String, String)> {
    let user_id = Uuid::new_v4();
    let event = IamDomainEvent::UserSignedUp(UserSignedUpEvent::verification(
        user_id,
        EMAIL.to_owned(),
        "signup-render-fixture".to_owned(),
        TOKEN,
        chrono::Utc::now() + chrono::Duration::hours(24),
        &fixture_key().public_key(),
    )?);
    let variables = extractor()?.extract_variables(&event).await?;
    ensure!(
        variables.get("user_id") == Some(&user_id.to_string()),
        "signup rendering must use the verified event aggregate"
    );
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/templates");
    let service = TeraTemplateService::new(TemplateConfig {
        template_dir: directory.to_string_lossy().into_owned(),
        ..TemplateConfig::default()
    })?;
    let rendered = service
        .render_template("user_signed_up", &CommunicationMode::Email, &variables)
        .await?;
    let RenderedTemplate::Email {
        text_body,
        html_body,
        ..
    } = rendered
    else {
        anyhow::bail!("signup must render an email");
    };
    Ok((
        text_body,
        html_body.context("signup must render its checked-in HTML template")?,
    ))
}

fn text_links(body: &str) -> Vec<&str> {
    body.split_whitespace()
        .filter(|word| word.starts_with("https://") || word.starts_with("http://"))
        .collect()
}

fn html_links(body: &str) -> anyhow::Result<Vec<String>> {
    // Narrow to the checked-in templates' quoted href attributes, then decode
    // HTML entities exactly once. Plain text must never use this decoder.
    body.split("href=\"")
        .skip(1)
        .map(|attribute| {
            let (value, _) = attribute
                .split_once('"')
                .context("signup template has an unterminated href")?;
            Ok(value
                .replace("&#x2F;", "/")
                .replace("&#x2f;", "/")
                .replace("&#x3D;", "=")
                .replace("&#x3d;", "=")
                .replace("&quot;", "\"")
                .replace("&#x27;", "'")
                .replace("&#39;", "'")
                .replace("&#38;", "&")
                .replace("&amp;", "&"))
        })
        .collect()
}

#[tokio::test]
// This shares the renderer's tracing callsite with the scoped log capture.
// Run all renderer callers in this binary under the same serial lock.
#[serial_test::serial]
async fn password_reset_delivers_the_same_fragment_link_in_html_and_text() -> anyhow::Result<()> {
    let user_id = Uuid::new_v4();
    let event = IamDomainEvent::PasswordResetRequested(PasswordResetRequestedEvent::new(
        user_id,
        EMAIL.to_owned(),
        TOKEN,
        chrono::Utc::now() + chrono::Duration::hours(24),
        &fixture_key().public_key(),
    )?);
    let mut variables = extractor()?.extract_variables(&event).await?;
    variables.insert("subject".to_owned(), "Password reset requested".to_owned());
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/templates");
    let service = TeraTemplateService::new(TemplateConfig {
        template_dir: directory.to_string_lossy().into_owned(),
        ..TemplateConfig::default()
    })?;
    let RenderedTemplate::Email {
        text_body,
        html_body,
        ..
    } = service
        .render_template(
            "password_reset_requested",
            &CommunicationMode::Email,
            &variables,
        )
        .await?
    else {
        anyhow::bail!("password reset must render an email");
    };
    let plain = text_links(&text_body);
    let html = html_links(&html_body.context("password reset must render HTML")?)?;
    ensure!(
        plain.len() == 1 && html.len() == 1,
        "both reset formats must provide a link"
    );
    ensure!(
        plain[0] == html[0],
        "both reset formats must use the same destination"
    );
    let url = Url::parse(plain[0]).context("reset destination must be a URL")?;
    ensure!(url.scheme() == "https" && url.path() == "/reset-password" && url.query().is_none());
    let fields = url::form_urlencoded::parse(url.fragment().unwrap_or("").as_bytes())
        .into_owned()
        .collect::<Vec<_>>();
    ensure!(fields.as_slice() == [("token".to_owned(), TOKEN.to_owned())]);
    Ok(())
}

fn assert_verification_destination(link: &str) -> anyhow::Result<Url> {
    let url = Url::parse(link)?;
    ensure!(
        url.scheme() == "https",
        "signup verification link must use HTTPS"
    );
    ensure!(
        url.host_str() == Some("www.oodhive.org") && url.path() == "/verify-email",
        "signup email must direct the recipient to the Web verification screen"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.fragment().is_none(),
        "verification destination must not introduce userinfo or a fragment"
    );
    let pairs: Vec<_> = url.query_pairs().into_owned().collect();
    ensure!(
        pairs.len() == 2,
        "verification link must contain exactly two query values"
    );
    let parameters: BTreeMap<_, _> = pairs.into_iter().collect();
    ensure!(
        parameters.get("email").map(String::as_str) == Some(EMAIL),
        "query decoding must preserve the recipient's literal plus sign"
    );
    ensure!(
        parameters.get("token").map(String::as_str) == Some(TOKEN),
        "query decoding must preserve the entire synthetic verification token"
    );
    Ok(url)
}

#[tokio::test]
#[serial_test::serial]
async fn signup_email_text_preserves_encoded_verification_query_values() -> anyhow::Result<()> {
    let (text, _) = render_signup().await?;
    let links = text_links(&text);
    ensure!(
        !links.is_empty(),
        "signup text email must include a verification link"
    );
    for link in links {
        ensure!(
            !link.contains("&amp;"),
            "plain-text links must not contain HTML escaping"
        );
        assert_verification_destination(link)?;
    }
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn signup_email_html_and_text_share_the_same_https_verification_destination(
) -> anyhow::Result<()> {
    let (text, html) = render_signup().await?;
    let text_links = text_links(&text);
    let html_links = html_links(&html)?;
    let first = text_links
        .first()
        .context("missing text verification link")?;
    ensure!(
        !html_links.is_empty(),
        "signup HTML must include a clickable verification link"
    );
    // Validate HTML independently before comparing it with the plain-text body.
    for link in html_links {
        let destination = assert_verification_destination(&link)?;
        ensure!(
            destination == Url::parse(first)?,
            "HTML and text must lead to the same verification destination"
        );
    }
    Ok(())
}

#[test]
fn signup_email_link_parser_distinguishes_html_entities_from_plain_text() -> anyhow::Result<()> {
    let plain = "https://example.invalid/verify-email?email=a%2Bb%40example.invalid&token=x%2By";
    let html = r#"<a href="https:&#x2F;&#x2F;example.invalid&#x2F;verify-email?email=a%2Bb%40example.invalid&amp;token=x%2By">Verify</a>"#;
    ensure!(
        text_links(plain) == vec![plain],
        "text parsing must preserve literal query separators"
    );
    ensure!(
        html_links(html)? == vec![plain],
        "HTML parsing must decode attribute entities"
    );
    let literal = "https://example.invalid/verify-email?token=x&amp;y";
    ensure!(
        text_links(literal) == vec![literal],
        "plain-text parsing must not silently HTML-decode a broken text link"
    );
    Ok(())
}

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
#[serial_test::serial]
async fn signup_email_rendering_does_not_log_verification_token_or_private_link(
) -> anyhow::Result<()> {
    // Existing scoped pattern: password_reset_requested_event_test.rs.
    let capture = LogCapture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();
    let (text, html) = render_signup().with_subscriber(subscriber).await?;
    let bytes = capture
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let logs = std::str::from_utf8(&bytes)?;
    ensure!(
        logs.contains("rendering email template"),
        "scoped capture must observe actual renderer activity"
    );
    ensure!(
        !logs.contains(TOKEN)
            && !logs.contains(
                &url::form_urlencoded::byte_serialize(TOKEN.as_bytes()).collect::<String>()
            ),
        "signup rendering must not log raw or encoded verification tokens"
    );
    let mut links: Vec<String> = text_links(&text).into_iter().map(str::to_owned).collect();
    links.extend(html_links(&html)?);
    ensure!(
        !links.is_empty(),
        "redaction witness requires a rendered private link"
    );
    ensure!(
        links.iter().all(|link| !logs.contains(link)),
        "signup rendering must not log rendered private verification links"
    );
    Ok(())
}
