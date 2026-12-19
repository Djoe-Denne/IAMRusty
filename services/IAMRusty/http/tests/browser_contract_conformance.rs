use axum::{body::to_bytes, response::IntoResponse};
use iam_http_server::{error::AuthError, handlers::user::UserResponse};
use rustycog::command::CommandError;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

const CONTRACT_JSON: &str = include_str!("../../../../contracts/web-backend-contract.json");

#[derive(Serialize)]
struct FlattenedAccountEnvelope {
    #[serde(flatten)]
    user: UserResponse,
    github_linked: bool,
}

#[tokio::test]
async fn iam_account_and_recovery_envelopes_match_web_contract() {
    let contract: Value = serde_json::from_str(CONTRACT_JSON).expect("contract json");
    let operations = contract["operations"].as_array().expect("operations");
    let account_op = operations
        .iter()
        .find(|entry| entry["id"] == "iam.browser.account")
        .expect("iam.browser.account");
    let required: BTreeSet<String> = account_op["response"]["backend_producer_schema"]["required"]
        .as_array()
        .expect("required")
        .iter()
        .map(|val| val.as_str().expect("field").to_string())
        .collect();

    let transcripts = contract["canonical_transcripts"]
        .as_array()
        .expect("transcripts");
    let transcript = transcripts
        .iter()
        .find(|entry| entry["id"] == "iam.browser.account_authenticated_read")
        .expect("iam transcript");

    let envelope = FlattenedAccountEnvelope {
        user: UserResponse {
            id: Uuid::parse_str("61cf918a-419e-48dd-9b25-2c8321f06e90").expect("id"),
            username: "Camille".to_string(),
            email: Some("camille@example.invalid".to_string()),
            avatar_url: None,
        },
        github_linked: false,
    };

    let serialized = serde_json::to_value(&envelope).expect("serialize");
    let actual_fields: BTreeSet<String> = serialized
        .as_object()
        .expect("object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(actual_fields, required);
    assert_eq!(&serialized, &transcript["response"]["body"]);

    // Verify password recovery error envelope invariant: error.status == HTTP status (400)
    // across all three frontend invalidTokenCodes ("invalid_token", "token_expired", "token_already_used").
    for expected_code in ["invalid_token", "token_expired", "token_already_used"] {
        let refusal = AuthError::password_reset_validate_failed(&CommandError::validation(
            expected_code,
            "Invalid or expired reset token",
        ));
        let response = refusal.into_response();
        let http_status = u64::from(response.status().as_u16());
        let body_bytes = to_bytes(response.into_body(), 8192).await.expect("bytes");
        let body_json: Value = serde_json::from_slice(&body_bytes).expect("error json");
        assert_eq!(http_status, 400);
        assert_eq!(body_json["error"]["status"].as_u64(), Some(http_status));
        assert_eq!(
            body_json["error"]["error_code"].as_str(),
            Some(expected_code)
        );
        assert!(body_json["error"]["message"].is_string());
    }
}
