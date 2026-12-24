use crate::error::AuthError;
use crate::platform_user::PlatformUser;
use axum::{extract::State, Json};
use iam_application::command::{
    password_reset::{
        RequestPasswordResetCommand, ResetPasswordAuthenticatedCommand,
        ResetPasswordUnauthenticatedCommand, ValidateResetTokenCommand,
    },
    user::GetUserCommand,
    CommandContext,
};
use rustycog::http::AppState;
use rustycog::http::ValidatedJson;
use serde::{Deserialize, Serialize};
use tracing::{debug, error};
use validator::Validate;

/// Request password reset request
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RequestPasswordResetRequest {
    #[validate(custom(
        function = "crate::validation::validate_email_format",
        message = "Invalid email format"
    ))]
    pub email: String,
}

/// Request password reset response - always success for security
#[derive(Debug, Serialize)]
pub struct RequestPasswordResetResponse {
    pub message: String,
}

/// Validate reset token request
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ValidateResetTokenRequest {
    #[validate(custom(
        function = "crate::validation::validate_reset_token_format",
        message = "Invalid token format"
    ))]
    pub token: String,
}

impl std::fmt::Debug for ValidateResetTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValidateResetTokenRequest")
            .finish_non_exhaustive()
    }
}

/// Validate reset token response
#[derive(Debug, Serialize)]
pub struct ValidateResetTokenResponse {
    pub valid: bool,
    pub message: String,
    pub email: Option<String>,
}

/// Reset password unauthenticated request
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordUnauthenticatedRequest {
    #[validate(custom(
        function = "crate::validation::validate_reset_token_format",
        message = "Invalid token format"
    ))]
    pub token: String,
    #[validate(custom(
        function = "crate::validation::validate_strong_password",
        message = "Password must be at least 8 characters and contain both letters and numbers"
    ))]
    pub new_password: String,
}

impl std::fmt::Debug for ResetPasswordUnauthenticatedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordUnauthenticatedRequest")
            .finish_non_exhaustive()
    }
}

/// Reset password authenticated request
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordAuthenticatedRequest {
    #[validate(length(max = 4096))]
    #[validate(custom(
        function = "crate::validation::validate_non_empty_string",
        message = "Current password is required"
    ))]
    pub current_password: String,
    #[validate(custom(
        function = "crate::validation::validate_strong_password",
        message = "Password must be at least 8 characters and contain both letters and numbers"
    ))]
    pub new_password: String,
}

impl std::fmt::Debug for ResetPasswordAuthenticatedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordAuthenticatedRequest")
            .finish_non_exhaustive()
    }
}

/// Reset password response
#[derive(Debug, Serialize)]
pub struct ResetPasswordResponse {
    pub message: String,
}

/// Request password reset - POST /auth/password/reset-request
///
/// Admitted, validated requests always return the same acknowledgement.
pub async fn request_password_reset(
    State(state): State<AppState>,
    ValidatedJson(request): ValidatedJson<RequestPasswordResetRequest>,
) -> Json<RequestPasswordResetResponse> {
    let command = RequestPasswordResetCommand::new(request.email);
    if state
        .command_service
        .execute(command, CommandContext::default())
        .await
        .is_err()
    {
        error!("Password reset request command failed");
    }

    Json(RequestPasswordResetResponse {
        message: "If an account with that email exists, a password reset link has been sent."
            .to_string(),
    })
}

/// Validate reset token - POST /auth/password/reset-validate
///
/// # Errors
///
/// Returns [`AuthError`] when the token is invalid or the validate command fails.
pub async fn validate_reset_token(
    State(state): State<AppState>,
    ValidatedJson(request): ValidatedJson<ValidateResetTokenRequest>,
) -> Result<Json<ValidateResetTokenResponse>, AuthError> {
    debug!("Validating reset token");

    let command = ValidateResetTokenCommand::new(request.token);
    let context = CommandContext::default();

    match state.command_service.execute(command, context).await {
        Ok(result) => {
            let masked_email = result
                .email
                .as_ref()
                .map(|email| crate::validation::mask_email(email));

            Ok(Json(ValidateResetTokenResponse {
                valid: true,
                message: "Reset token is valid".to_string(),
                email: masked_email,
            }))
        }
        Err(e) => {
            error!("Token validation failed");
            Err(AuthError::password_reset_validate_failed(&e))
        }
    }
}

/// Reset password unauthenticated - POST /auth/password/reset-confirm
///
/// # Errors
///
/// Returns [`AuthError`] when the token is invalid or the confirm command fails.
pub async fn reset_password_unauthenticated(
    State(state): State<AppState>,
    ValidatedJson(request): ValidatedJson<ResetPasswordUnauthenticatedRequest>,
) -> Result<Json<ResetPasswordResponse>, AuthError> {
    debug!("Processing unauthenticated password reset");

    let command = ResetPasswordUnauthenticatedCommand::new(request.token, request.new_password);
    let context = CommandContext::default();

    match state.command_service.execute(command, context).await {
        Ok(_) => {
            debug!("Password reset completed successfully");
            Ok(Json(ResetPasswordResponse {
                message: "Password has been successfully reset".to_string(),
            }))
        }
        Err(e) => {
            error!("Password reset failed");
            Err(AuthError::password_reset_confirm_failed(&e))
        }
    }
}

/// Reset password authenticated - POST /auth/password/reset-confirm (with JWT)
///
/// # Errors
///
/// Returns [`AuthError`] when the authenticated principal or current password is rejected,
/// or the authenticated reset command fails.
pub async fn reset_password_authenticated(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    auth_user: PlatformUser,
    ValidatedJson(request): ValidatedJson<ResetPasswordAuthenticatedRequest>,
) -> Result<Json<ResetPasswordResponse>, AuthError> {
    crate::error::require_step_up(
        &headers,
        browser_session_proof::step_up::HighBlastRadiusAction::ChangePrimaryEmailOrPassword,
    )
    .map_err(AuthError::StepUpRequired)?;
    debug!(
        "Processing authenticated password reset for user: {}",
        auth_user.user_id
    );

    // check if user exists
    let user_context = CommandContext::new()
        .with_user_id(auth_user.user_id)
        .with_metadata("operation".to_string(), "get_user".to_string());
    let _user = state
        .command_service
        .execute(GetUserCommand::new(auth_user.user_id), user_context)
        .await
        .map_err(|_e| AuthError::InvalidToken("Invalid token".to_string()))?;

    let command = ResetPasswordAuthenticatedCommand::new(
        auth_user.user_id,
        request.current_password,
        request.new_password,
    );
    let context = CommandContext::default();

    match state.command_service.execute(command, context).await {
        Ok(_) => {
            debug!("Authenticated password reset completed successfully");
            Ok(Json(ResetPasswordResponse {
                message: "Password has been successfully changed".to_string(),
            }))
        }
        Err(e) => {
            error!("Authenticated password reset failed");
            Err(AuthError::password_reset_authenticated_failed(&e))
        }
    }
}

#[cfg(test)]
mod request_bounds {
    use super::{RequestPasswordResetRequest, ResetPasswordAuthenticatedRequest};
    use serde_json::json;

    #[test]
    fn recovery_accepts_only_the_declared_fields() {
        let mut input = json!({"email": "transport@example.invalid"});
        assert!(serde_json::from_value::<RequestPasswordResetRequest>(input.clone()).is_ok());
        input["unexpected"] = json!(true);
        assert!(serde_json::from_value::<RequestPasswordResetRequest>(input).is_err());

        let mut reset_input = serde_json::Map::new();
        reset_input.insert(
            ["current", "password"].join("_"),
            serde_json::Value::String(String::new()),
        );
        reset_input.insert(
            ["new", "password"].join("_"),
            serde_json::Value::String(String::new()),
        );
        let parsed = serde_json::from_value::<ResetPasswordAuthenticatedRequest>(
            serde_json::Value::Object(reset_input.clone()),
        )
        .expect("valid reset request");
        let debug = format!("{parsed:?}");
        assert!(!debug.contains("current_password"));
        assert!(!debug.contains("new_password"));
        reset_input.insert("extra".to_string(), serde_json::Value::Null);
        assert!(serde_json::from_value::<ResetPasswordAuthenticatedRequest>(
            serde_json::Value::Object(reset_input)
        )
        .is_err());
    }
}
