use axum::{
    http::StatusCode,
    response::{IntoResponse, Json, Response},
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

    #[error("Internal server error: {message}")]
    Internal { message: String },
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
}
