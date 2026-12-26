use axum::{
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use browser_session_proof::step_up::{
    check_header_step_up, HighBlastRadiusAction, StepUpRequiredError, STEP_UP_VERIFIED_AT_HEADER,
};
use chrono;
use hive_application::{ApiErrorResponse, ApplicationError};
use rustycog::core::error::DomainError;
use thiserror::Error;

/// HTTP-specific errors
#[derive(Debug, Error)]
pub enum HttpError {
    #[error("Application error: {0}")]
    Application(#[from] ApplicationError),

    #[error("Validation error: {message}")]
    Validation { message: String },

    #[error("Authentication required")]
    Unauthorized,

    #[error("Access forbidden")]
    Forbidden,

    #[error("Not found")]
    NotFound,

    #[error("Bad request: {message}")]
    BadRequest { message: String },

    #[error("Conflict: {message}")]
    Conflict { message: String },

    #[error("Address verification required")]
    EmailMismatchRequiresLinking,

    #[error("Invitation service unavailable")]
    InvitationUnavailable,

    #[error("Request entity too large")]
    PayloadTooLarge,

    #[error("Rate limit exceeded")]
    RateLimit,

    #[error("Fresh step-up verification required")]
    StepUpRequired(StepUpRequiredError),
    #[error("Internal server error: {message}")]
    Internal { message: String },
}

impl From<StepUpRequiredError> for HttpError {
    fn from(value: StepUpRequiredError) -> Self {
        Self::StepUpRequired(value)
    }
}

/// Enforce `< 300 s` step-up freshness on high-blast-radius Hive mutations.
///
/// # Errors
/// Returns [`StepUpRequiredError`] when gateway step-up proof is missing or stale.
pub(crate) fn require_step_up(
    headers: &HeaderMap,
    action: HighBlastRadiusAction,
) -> Result<(), StepUpRequiredError> {
    let has_gateway = headers.contains_key("x-principal-iss");
    let count = headers.get_all(STEP_UP_VERIFIED_AT_HEADER).iter().count();
    let raw = headers
        .get(STEP_UP_VERIFIED_AT_HEADER)
        .and_then(|v| v.to_str().ok());
    check_header_step_up(action, has_gateway, count, raw, chrono::Utc::now())
}

pub(crate) fn step_up_denial(
    headers: &HeaderMap,
    action: HighBlastRadiusAction,
) -> Option<Response> {
    require_step_up(headers, action)
        .err()
        .map(|err| HttpError::StepUpRequired(err).into_response())
}

/// Enforce step-up freshness whenever an organization role assignment grants `Admin`.
///
/// # Errors
/// Returns [`HttpError::StepUpRequired`] if `roles` includes `Admin` and step-up proof is missing/stale.
pub(crate) fn require_admin_role_step_up(
    headers: &HeaderMap,
    roles: &[hive_application::dto::MemberRole],
) -> Result<(), HttpError> {
    if roles.iter().any(|role| {
        matches!(
            role.permissions,
            hive_application::dto::MemberRolePermission::Admin
        )
    }) {
        require_step_up(headers, HighBlastRadiusAction::ElevateOrganizationRole)?;
    }
    Ok(())
}

fn error_body(error_type: &str, message: impl Into<String>) -> ApiErrorResponse {
    ApiErrorResponse {
        error_type: error_type.to_string(),
        message: message.into(),
        timestamp: chrono::Utc::now(),
        request_id: None,
        details: None,
        validation_errors: None,
    }
}

fn domain_response(error: DomainError) -> (StatusCode, ApiErrorResponse) {
    let status = match &error {
        DomainError::EntityNotFound { .. } => StatusCode::NOT_FOUND,
        DomainError::InvalidInput { .. } => StatusCode::BAD_REQUEST,
        DomainError::BusinessRuleViolation { .. } => StatusCode::UNPROCESSABLE_ENTITY,
        DomainError::Unauthorized { .. } => StatusCode::UNAUTHORIZED,
        DomainError::ResourceAlreadyExists { .. } => StatusCode::CONFLICT,
        DomainError::PermissionDenied { .. } => StatusCode::FORBIDDEN,
        DomainError::ExternalServiceError { .. } => StatusCode::BAD_GATEWAY,
        DomainError::Internal { .. } => {
            tracing::error!("Hive internal domain error");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                error_body("internal_error", "Internal server error"),
            );
        }
    };
    (
        status,
        ApiErrorResponse::from(ApplicationError::Domain(error)),
    )
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let (status, error_response) = match self {
            Self::Application(app_error) => {
                // Convert ApplicationError to appropriate HTTP status and response
                match app_error {
                    ApplicationError::OrganizationAdmission(refusal) => {
                        return crate::organization_admission::refusal(refusal);
                    }
                    ApplicationError::Domain(domain_error) => domain_response(domain_error),
                    ApplicationError::ValidationError(_) => {
                        (StatusCode::BAD_REQUEST, ApiErrorResponse::from(app_error))
                    }
                    ApplicationError::ExternalService { .. } => {
                        (StatusCode::BAD_GATEWAY, ApiErrorResponse::from(app_error))
                    }
                    ApplicationError::RateLimit { .. } => (
                        StatusCode::TOO_MANY_REQUESTS,
                        ApiErrorResponse::from(app_error),
                    ),
                    ApplicationError::Internal { .. } => {
                        tracing::error!(error = %app_error, "Hive internal application error");
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            error_body("internal_error", "Internal server error"),
                        )
                    }
                }
            }
            Self::BadRequest { message } => {
                (StatusCode::BAD_REQUEST, error_body("bad_request", message))
            }
            Self::Validation { message } => (
                StatusCode::BAD_REQUEST,
                error_body("validation_error", message),
            ),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                error_body("unauthorized", "Authentication required"),
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                error_body("forbidden", "Access forbidden"),
            ),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                error_body("not_found", "Resource not found"),
            ),
            Self::Conflict { message } => (StatusCode::CONFLICT, error_body("conflict", message)),
            Self::EmailMismatchRequiresLinking => (
                StatusCode::CONFLICT,
                error_body(
                    hive_application::usecase::invitation::EMAIL_MISMATCH,
                    "Verify the invited address or switch accounts",
                ),
            ),
            Self::InvitationUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                error_body("invitation_unavailable", "Invitation service unavailable"),
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                error_body("payload_too_large", "Request entity too large"),
            ),
            Self::RateLimit => (
                StatusCode::TOO_MANY_REQUESTS,
                error_body("rate_limit_exceeded", "Rate limit exceeded"),
            ),
            Self::StepUpRequired(err) => {
                return (
                    StatusCode::FORBIDDEN,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(err),
                )
                    .into_response();
            }
            Self::Internal { message } => {
                tracing::error!(error = %message, "Hive internal HTTP error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    error_body("internal_error", "Internal server error"),
                )
            }
        };

        (status, Json(error_response)).into_response()
    }
}

#[cfg(test)]
pub(crate) fn test_state(secret: &str) -> axum::extract::State<rustycog::http::AppState> {
    use rustycog::command::{CommandRegistry, GenericCommandService};
    use rustycog::http::{AppState, UserIdExtractor};
    use rustycog::permission::InMemoryPermissionChecker;
    use std::sync::Arc;

    axum::extract::State(AppState::new(
        Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
        UserIdExtractor::from_resolved_secret(secret).unwrap(),
        Arc::new(InMemoryPermissionChecker::new()),
    ))
}

#[cfg(test)]
pub(crate) async fn test_actor() -> rustycog::http::AuthPrincipal {
    use axum::extract::FromRequestParts;
    use axum::http::Request;
    use rustycog::http::{AuthPrincipal, JwtPrincipal};
    use rustycog::permission::PrincipalPolicy;
    use std::sync::Arc;
    use uuid::Uuid;

    let (mut parts, ()) = Request::new(()).into_parts();
    parts.extensions.insert(JwtPrincipal {
        iss: "https://iam.example".into(),
        sub: Uuid::new_v4(),
        org: None,
    });
    parts.extensions.insert(Arc::new(
        PrincipalPolicy::new("https://iam.example", false).unwrap(),
    ));
    AuthPrincipal::from_request_parts(&mut parts, &())
        .await
        .unwrap()
}

#[cfg(test)]
mod internal_redaction_tests {
    use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
    use hive_application::ApplicationError;
    use rustycog::core::error::DomainError;

    use super::HttpError;

    #[tokio::test]
    async fn internal_errors_never_disclose_diagnostic_messages_in_http_payload() {
        for err in [
            HttpError::Internal {
                message: "pq: password authentication failed for host db.internal".into(),
            },
            HttpError::Application(ApplicationError::internal_error(
                "secret-pool-connection-string",
            )),
            HttpError::Application(ApplicationError::Domain(DomainError::internal_error(
                "constraint organization_invitations_token_key failed",
            ))),
        ] {
            let response = err.into_response();
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(text.contains("\"Internal server error\""));
            assert!(!text.contains("db.internal"));
            assert!(!text.contains("secret-pool"));
            assert!(!text.contains("organization_invitations_token_key"));
        }
    }

    #[tokio::test]
    async fn step_up_required_error_emits_canonical_403_json_contract() {
        use axum::http::{header, HeaderMap, HeaderValue};
        use browser_session_proof::step_up::{
            HighBlastRadiusAction, STEP_UP_MAX_AGE_SECS, STEP_UP_REQUIRED_CODE,
            STEP_UP_VERIFIED_AT_HEADER,
        };

        let mut stale = HeaderMap::new();
        stale.insert(
            "x-principal-iss",
            HeaderValue::from_static("https://iam.test"),
        );
        stale.insert(
            STEP_UP_VERIFIED_AT_HEADER,
            HeaderValue::from_str(&(chrono::Utc::now().timestamp() - 301).to_string()).unwrap(),
        );
        let err =
            super::require_step_up(&stale, HighBlastRadiusAction::DeleteOrArchiveOrganization)
                .expect_err("stale step-up must fail closed");
        let response = HttpError::from(err).into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(body["error_code"], STEP_UP_REQUIRED_CODE);
        assert_eq!(body["action"], "delete_or_archive_organization");
        assert_eq!(body["max_age_secs"], STEP_UP_MAX_AGE_SECS);
    }
}
