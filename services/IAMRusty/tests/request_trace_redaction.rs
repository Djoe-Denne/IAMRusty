//! Request-level DEBUG capture around actual handlers and outbound error paths.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
mod utils;

use anyhow::Context as _;
use browser_session_client::{check_status, error, safe_json, BrowserSession};
use reqwest::{header, Client, Method, StatusCode};
use serde_json::json;
use serial_test::serial;
use std::{
    io::Write,
    sync::{Arc, Mutex},
};
use tracing::instrument::WithSubscriber;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("capture lock")
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

async fn setup_captured_browser_server(
    capture: &Capture,
) -> anyhow::Result<(common::TestFixture, String, Client)> {
    let subscriber = Arc::new(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(capture.clone())
            .finish(),
    );
    Box::pin(browser_tls::setup_test_server_browser_tls_with_layer(
        |router| {
            router.layer(axum::middleware::from_fn(
                move |request: axum::extract::Request, next: axum::middleware::Next| {
                    let subscriber = subscriber.clone();
                    async move {
                        tracing::debug!(event = "e4_request_capture", "request capture witness");
                        next.run(request).await
                    }
                    .with_subscriber(subscriber)
                },
            ))
        },
    ))
    .await
}

fn assert_redacted_logs(capture: &Capture, state: &str, location: &str, cookies: &str) {
    let captured = capture.0.lock().expect("capture lock").clone();
    let logs = String::from_utf8_lossy(&captured);
    assert!(
        logs.matches("e4_request_capture").count() >= 7,
        "request-level subscriber must witness the fixture requests"
    );
    for secret in ["SentinelABC", state, location].into_iter().chain(
        cookies
            .split("; ")
            .filter_map(|pair| pair.split_once('=').map(|(_, value)| value)),
    ) {
        assert!(
            !logs.contains(secret),
            "DEBUG logs must redact credential data"
        );
    }
}

#[tokio::test]
#[serial]
async fn real_request_logs_do_not_expose_credentials_raw_oauth_urls_states_or_vendor_body(
) -> anyhow::Result<()> {
    let capture = Capture::default();
    let (fixture, base, client) = setup_captured_browser_server(&capture).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let mut password_browser = BrowserSession::new(client.clone(), &base)?;
            let login = password_browser
                .signed(Method::POST, "password")
                .await?
                .json(&json!({
                    "email": "SentinelABC-account@example.com",
                    "password": "SentinelABC-Password1a!"
                }))
                .send()
                .await?;
            error(login, StatusCode::UNAUTHORIZED, "invalid_credentials").await?;

            let idp = fixtures::IdpConnectFixtures::service().await;
            idp.reset().await;
            idp.mock_authorize_browser_github().await;
            let vendor = rustycog::testing::wiremock::get_mock_server().await;
            let completion_path = format!(
                "/oauth-connect/github{}",
                idp_connect_contract::dto::COMPLETE_AUTHORIZATION_PATH
            );
            wiremock::Mock::given(wiremock::matchers::method("POST"))
                .and(wiremock::matchers::path(&completion_path))
                .respond_with(
                    wiremock::ResponseTemplate::new(500)
                        .set_body_string("SentinelABC-vendor-body-with-test-credential"),
                )
                .mount(&vendor)
                .await;
            let mut provider_browser = BrowserSession::new(client.clone(), &base)?;
            let begin = provider_browser
                .signed(Method::POST, "github/start")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            check_status(&begin, StatusCode::OK, "browser GitHub start")?;
            provider_browser.remember_cookies(&begin)?;
            let begin = safe_json(begin).await?;
            let location = begin["authorization_url"]
                .as_str()
                .context("authorize URL")?;
            let state = url::Url::parse(location)
                .map_err(|_| anyhow::anyhow!("invalid authorize URL"))?
                .query_pairs()
                .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
                .context("persisted state")?;
            let callback = provider_browser
                .github_callback(&[
                    ("code", "SentinelABC-authorization-code"),
                    ("state", &state),
                ])?
                .build()
                .map_err(|_| anyhow::anyhow!("callback request could not be built"))?;
            let cookies = callback.headers()[header::COOKIE].to_str()?.to_owned();
            let callback = client
                .execute(callback)
                .await
                .map_err(|_| anyhow::anyhow!("callback transport failed"))?;
            check_status(&callback, StatusCode::SEE_OTHER, "browser GitHub callback")?;
            let complete = provider_browser
                .signed(Method::POST, "complete")
                .await?
                .json(&json!({}))
                .send()
                .await?;
            error(
                complete,
                StatusCode::BAD_REQUEST,
                "provider_authentication_failed",
            )
            .await?;
            assert_eq!(
                idp.received_requests()
                    .await
                    .iter()
                    .filter(|request| request.url.path() == completion_path)
                    .count(),
                1,
                "upstream sentinel body path must actually have been exercised"
            );
            let rejected = client
                .get(format!("{base}/api/me"))
                .bearer_auth("SentinelABC-invalid-bearer")
                .send()
                .await?;
            check_status(&rejected, StatusCode::UNAUTHORIZED, "bearer rejection")?;
            assert_redacted_logs(&capture, &state, location, &cookies);
            Ok(())
        }),
    )
    .await
}
