//! Authenticated account-owned TOTP enrollment routes.

use crate::{platform_user::PlatformUser, AuthError};
use axum::{
    extract::{rejection::JsonRejection, OriginalUri, Path},
    http::{header::CACHE_CONTROL, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use iam_application::usecase::login::LoginUseCase;
use iam_domain::port::totp::TotpError;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

pub const STATUS: &str = "/api/me/totp";
pub const ENROLLMENT: &str = "/api/me/totp/enrollment";
pub const CONFIRM: &str = "/api/me/totp/enrollment/confirm";
pub const CANCEL: &str = "/api/me/totp/enrollment/{enrollment_id}";

#[derive(Serialize)]
struct EnrollmentResponse {
    enrollment_id: Uuid,
    otpauth_uri: String,
}

#[derive(Serialize)]
struct StatusResponse {
    enabled: bool,
    enrollment_available: bool,
}

pub async fn status(
    owner: PlatformUser,
    OriginalUri(uri): OriginalUri,
    Extension(login): Extension<Arc<dyn LoginUseCase>>,
) -> impl IntoResponse {
    let response = if uri.query().is_some() {
        StatusCode::BAD_REQUEST.into_response()
    } else {
        match login.totp_status(owner.user_id).await {
            Ok(status) => Json(StatusResponse {
                enabled: status.enabled,
                enrollment_available: status.enrollment_available,
            })
            .into_response(),
            Err(error) => enrollment_error(&error).into_response(),
        }
    };
    ([(CACHE_CONTROL, "no-store")], response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRequest {
    enrollment_id: Uuid,
    current_password: String,
    code: String,
}

pub async fn begin(
    headers: axum::http::HeaderMap,
    owner: PlatformUser,
    Extension(login): Extension<Arc<dyn LoginUseCase>>,
) -> Result<impl IntoResponse, AuthError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::ChangeMfaOrRecoveryFactors,
    )
    .map_err(AuthError::StepUpRequired)?;
    let enrollment = login
        .begin_totp(owner.user_id)
        .await
        .map_err(|error| enrollment_error(&error))?;
    Ok((
        StatusCode::CREATED,
        [(CACHE_CONTROL, "no-store")],
        Json(EnrollmentResponse {
            enrollment_id: enrollment.id,
            otpauth_uri: enrollment.otpauth_uri,
        }),
    ))
}

pub async fn confirm(
    headers: axum::http::HeaderMap,
    owner: PlatformUser,
    Extension(login): Extension<Arc<dyn LoginUseCase>>,
    request: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<impl IntoResponse, AuthError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::ChangeMfaOrRecoveryFactors,
    )
    .map_err(AuthError::StepUpRequired)?;
    let Json(request) = request.map_err(|_| invalid_confirmation())?;
    if request.current_password.len() > 4096
        || request.current_password.trim().is_empty()
        || request.code.len() != 6
        || !request.code.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(invalid_confirmation());
    }
    let recovery_code = login
        .confirm_totp(
            owner.user_id,
            request.enrollment_id,
            &request.current_password,
            &request.code,
        )
        .await
        .map_err(|error| enrollment_error(&error))?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "recovery_code": recovery_code })),
    ))
}

pub async fn cancel(
    headers: axum::http::HeaderMap,
    owner: PlatformUser,
    Extension(login): Extension<Arc<dyn LoginUseCase>>,
    Path(enrollment_id): Path<Uuid>,
) -> Result<StatusCode, AuthError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::ChangeMfaOrRecoveryFactors,
    )
    .map_err(AuthError::StepUpRequired)?;
    login
        .cancel_totp(owner.user_id, enrollment_id)
        .await
        .map_err(|error| enrollment_error(&error))?;
    Ok(StatusCode::NO_CONTENT)
}

fn invalid_confirmation() -> AuthError {
    protocol_error(
        "totp_enrollment",
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_totp_confirmation",
        "Invalid authenticator confirmation",
    )
}

fn enrollment_error(error: &TotpError) -> AuthError {
    let (status, code, message) = match error {
        TotpError::InvalidProof | TotpError::Required => (
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "Invalid password or authenticator code",
        ),
        TotpError::NotFound => (
            StatusCode::NOT_FOUND,
            "enrollment_not_found",
            "Enrollment not found",
        ),
        TotpError::Conflict => (
            StatusCode::CONFLICT,
            "enrollment_not_available",
            "Initial enrollment is not available for this account",
        ),
        TotpError::Throttled => (
            StatusCode::TOO_MANY_REQUESTS,
            "totp_throttled",
            "Too many authenticator attempts",
        ),
        TotpError::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "totp_unavailable",
            "Authenticator service unavailable",
        ),
    };
    protocol_error("totp_enrollment", status, code, message)
}

pub fn protocol_error(operation: &str, status: StatusCode, code: &str, message: &str) -> AuthError {
    AuthError::OAuth {
        operation: operation.to_owned(),
        error_code: code.to_owned(),
        message: message.to_owned(),
        status,
    }
}
