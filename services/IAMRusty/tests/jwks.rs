//! The issuer registry remains public for supported signed credentials.
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
mod utils;

use reqwest::StatusCode;
use serde_json::Value;
use serial_test::serial;

#[tokio::test]
#[serial]
async fn public_jwks_returns_json_and_rejects_post() {
    let (fixture, base, client) = Box::pin(common::setup_test_server())
        .await
        .expect("IAM test listener");
    fixture_cleanup::run(&fixture, async {
        let endpoint = format!("{base}/.well-known/jwks.json");
        let response = client.get(&endpoint).send().await.expect("public JWKS");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[reqwest::header::CONTENT_TYPE],
            "application/json"
        );
        let body: Value = response.json().await.expect("JWKS JSON");
        assert!(body["keys"].is_array(), "JWKS publishes a keys array");
        let refused = client
            .post(endpoint)
            .send()
            .await
            .expect("JWKS method refusal");
        assert_eq!(refused.status(), StatusCode::METHOD_NOT_ALLOWED);
    })
    .await;
}
