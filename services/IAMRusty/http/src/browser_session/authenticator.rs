use super::{invalid_request, object_body, request_proof, BrowserHttpContext, BrowserRejection};
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use iam_domain::port::browser_session::{
    AuthenticatorAction, AuthenticatorResult, BrowserOperation,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Body {
    Request {},
    Begin { request_id: Uuid },
    Recover { recovery_code: String },
    Confirm { enrollment_id: Uuid, code: String },
    Cancel { enrollment_id: Uuid },
}

impl Body {
    fn action(self, operation: BrowserOperation) -> Result<AuthenticatorAction, BrowserRejection> {
        match (operation, self) {
            (BrowserOperation::Authenticator, Self::Request {}) => Ok(AuthenticatorAction::Request),
            (BrowserOperation::Authenticator, Self::Begin { request_id }) => {
                Ok(AuthenticatorAction::Begin { request_id })
            }
            (BrowserOperation::Mfa, Self::Recover { recovery_code }) => {
                Ok(AuthenticatorAction::Recover { recovery_code })
            }
            (
                _,
                Self::Confirm {
                    enrollment_id,
                    code,
                },
            ) if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) => {
                Ok(AuthenticatorAction::Confirm {
                    enrollment_id,
                    code,
                })
            }
            (_, Self::Cancel { enrollment_id }) => {
                Ok(AuthenticatorAction::Cancel { enrollment_id })
            }
            _ => Err(invalid_request()),
        }
    }
}

pub(super) async fn change(
    context: &BrowserHttpContext,
    headers: &HeaderMap,
    bytes: &[u8],
    operation: BrowserOperation,
) -> Result<Response, BrowserRejection> {
    let action = object_body::<Body>(bytes)?.action(operation)?;
    let (reference, proof) = request_proof(headers, operation)?;
    let result = context
        .service
        .change_authenticator(
            operation,
            &reference,
            proof,
            action,
            context.replicated_account(),
        )
        .await?;
    // Neither proof branch issues or replaces a cookie. Recovery leaves the
    // browser signed out; only the writer can retain a reauthenticated session.
    Ok(match result {
        AuthenticatorResult::Requested(id) => {
            (StatusCode::CREATED, Json(json!({"request_id": id}))).into_response()
        }
        AuthenticatorResult::Prepared(setup) => (
            StatusCode::CREATED,
            Json(json!({
                "enrollment_id": setup.id, "otpauth_uri": setup.otpauth_uri
            })),
        )
            .into_response(),
        AuthenticatorResult::Confirmed(code) => {
            Json(json!({"recovery_code": code})).into_response()
        }
        AuthenticatorResult::Cancelled => Json(json!({"state": "cancelled"})).into_response(),
    })
}
