//! S5: real accepted TCP source, no manually injected ConnectInfo/peer certificate.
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
use browser_session_client::BrowserSession;
use iam_configuration::security::AuthRateLimitConfig;
use reqwest::{Method, StatusCode};
use serde_json::json;
use serial_test::serial;

#[tokio::test]
#[serial]
async fn changing_untrusted_xff_cannot_change_the_actual_transport_source_budget(
) -> anyhow::Result<()> {
    let limits = AuthRateLimitConfig {
        source_limit: 2,
        account_limit: 1000,
        ..AuthRateLimitConfig::default()
    };
    let (fixture, base, client) = Box::pin(
        browser_tls::setup_test_server_browser_tls_with_rate_limits(limits),
    )
    .await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        for (index, source) in ["198.51.100.1", "203.0.113.2", "192.0.2.3"]
            .into_iter()
            .enumerate()
        {
            let mut session = BrowserSession::new(client.clone(), &base)?;
            let response = session
                .signed(Method::POST, "password")
                .await?
                .header("x-forwarded-for", source)
                .header("x-principal-sub", uuid::Uuid::new_v4().to_string())
                .json(&json!({
                    "email": format!("source-budget-{index}@example.com"),
                    "password": "SentinelABC-WrongPassword1a!"
                }))
                .send()
                .await?;
            assert_eq!(
                response.status(),
                if index < 2 { StatusCode::UNAUTHORIZED } else { StatusCode::TOO_MANY_REQUESTS },
                "OS source must remain the same; arbitrary XFF/principal fields confer no proxy trust"
            );
            assert!(!response.text().await?.contains("SentinelABC"));
        }
        Ok(())
    })).await
}
