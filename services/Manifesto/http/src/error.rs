use axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use browser_session_proof::step_up::{
    check_header_step_up, HighBlastRadiusAction, StepUpRequiredError, STEP_UP_VERIFIED_AT_HEADER,
};
use manifesto_application::organization_budget::Refusal;
use rustycog::command::CommandError;
use serde_json::json;

#[derive(Debug)]
pub enum HttpError {
    OrganizationBudget(Refusal),
    ProtectionUnavailable,
    StepUpRequired(StepUpRequiredError),
    BadRequest { message: String },
    Unauthorized { message: String },
    Forbidden { message: String },
    NotFound { message: String },
    Conflict { message: String },
    Validation { message: String },
    Internal { message: String },
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let (status, error_message) = match self {
            Self::OrganizationBudget(refusal) => {
                return crate::organization_budget::refusal(refusal);
            }
            Self::ProtectionUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Protected project unavailable".into(),
            ),
            Self::StepUpRequired(err) => {
                return (
                    StatusCode::FORBIDDEN,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(err),
                )
                    .into_response();
            }
            Self::BadRequest { message } => (StatusCode::BAD_REQUEST, message),
            Self::Unauthorized { message } => (StatusCode::UNAUTHORIZED, message),
            Self::Forbidden { message } => (StatusCode::FORBIDDEN, message),
            Self::NotFound { message } => (StatusCode::NOT_FOUND, message),
            Self::Conflict { message } => (StatusCode::CONFLICT, message),
            Self::Validation { message } => (StatusCode::UNPROCESSABLE_ENTITY, message),
            Self::Internal { message } => {
                tracing::error!(error = %message, "Manifesto internal HTTP error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".into(),
                )
            }
        };

        let body = Json(json!({
            "error": error_message,
        }));

        (status, body).into_response()
    }
}

/// Enforce `< 300 s` step-up freshness on high-blast-radius Manifesto mutations.
///
/// # Errors
/// Returns [`HttpError::StepUpRequired`] when browser step-up proof is missing or stale.
pub(crate) fn require_step_up(
    headers: &HeaderMap,
    action: HighBlastRadiusAction,
) -> Result<(), HttpError> {
    let has_principal = headers.contains_key("x-principal-iss");
    let count = headers.get_all(STEP_UP_VERIFIED_AT_HEADER).iter().count();
    let raw = headers
        .get(STEP_UP_VERIFIED_AT_HEADER)
        .and_then(|v| v.to_str().ok());
    check_header_step_up(action, has_principal, count, raw, chrono::Utc::now())
        .map_err(HttpError::StepUpRequired)
}

/// Map `CommandError` to `HttpError`
#[must_use]
pub fn error_mapper(error: CommandError) -> HttpError {
    if let Some(refusal) = Refusal::from_command(&error) {
        return HttpError::OrganizationBudget(refusal);
    }
    match error {
        CommandError::Validation { message, .. } => HttpError::Validation { message },
        CommandError::Authentication { code, message } => match code.as_str() {
            "permission_denied" => HttpError::Forbidden { message },
            _ => HttpError::Unauthorized { message },
        },
        CommandError::Business { code, message } => match code.as_str() {
            "protection_unavailable" => HttpError::ProtectionUnavailable,
            "not_found" => HttpError::NotFound { message },
            "already_exists" | "conflict" => HttpError::Conflict { message },
            "permission_denied" | "forbidden" => HttpError::Forbidden { message },
            _ => HttpError::BadRequest { message },
        },
        CommandError::Infrastructure { message, .. }
        | CommandError::RetryExhausted { message, .. }
        | CommandError::Timeout { message, .. } => HttpError::Internal { message },
    }
}

#[cfg(test)]
mod tests {
    use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
    use rustycog::command::CommandError;

    #[test]
    fn organization_refusals_keep_status_and_bounded_retry_through_commands() {
        let response =
            error_mapper(CommandError::business("organization_rate_limited", "17")).into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()["retry-after"], "17");
        assert_eq!(response.headers()["cache-control"], "no-store");
        for (code, message) in [
            ("organization_budget_unavailable", "Unavailable"),
            ("organization_rate_limited", "not a delay"),
        ] {
            let response = error_mapper(CommandError::business(code, message)).into_response();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(!response.headers().contains_key("retry-after"));
        }
    }

    use super::{error_mapper, HttpError};

    #[tokio::test]
    async fn internal_errors_redact_diagnostic_details_from_http_response() {
        for err in [
            HttpError::Internal {
                message: "sqlx: error connecting to postgres://manifesto_dev".into(),
            },
            error_mapper(CommandError::infrastructure(
                "db_down",
                "pool timed out waiting for internal-pg.cluster.local",
            )),
        ] {
            let response = err.into_response();
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert_eq!(text, r#"{"error":"Internal server error"}"#);
        }
    }

    #[tokio::test]
    async fn step_up_required_error_emits_canonical_403_contract() {
        use axum::http::{header, HeaderMap};
        use browser_session_proof::step_up::{
            check_header_step_up_mode, HighBlastRadiusAction, STEP_UP_MAX_AGE_SECS,
            STEP_UP_REQUIRED_CODE, STEP_UP_VERIFIED_AT_HEADER,
        };

        let direct = HeaderMap::new();
        assert!(check_header_step_up_mode(
            HighBlastRadiusAction::MakeProjectPublic,
            false,
            0,
            None,
            chrono::Utc::now(),
            false
        )
        .is_ok());
        assert!(check_header_step_up_mode(
            HighBlastRadiusAction::MakeProjectPublic,
            false,
            0,
            None,
            chrono::Utc::now(),
            true
        )
        .is_err());
        let _ = direct;

        let mut fresh = HeaderMap::new();
        fresh.insert(
            "x-principal-iss",
            "https://iam.example/iam".parse().expect("iss"),
        );
        fresh.insert(
            STEP_UP_VERIFIED_AT_HEADER,
            chrono::Utc::now().to_rfc3339().parse().expect("ts"),
        );
        assert!(super::require_step_up(&fresh, HighBlastRadiusAction::MakeProjectPublic).is_ok());

        let mut stale = HeaderMap::new();
        stale.insert(
            "x-principal-iss",
            "https://iam.example/iam".parse().expect("iss"),
        );
        let err = super::require_step_up(&stale, HighBlastRadiusAction::MakeProjectPublic)
            .expect_err("missing step-up must deny");
        let resp = err.into_response();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024).await.expect("bytes"))
                .expect("json");
        assert_eq!(body["error_code"], STEP_UP_REQUIRED_CODE);
        assert_eq!(body["action"], "make_project_public");
        assert_eq!(body["max_age_secs"], STEP_UP_MAX_AGE_SECS);
    }
}
