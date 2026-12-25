use crate::oauth_browser::{
    validate_authorization_pkce, CallbackIntent, OAuthRouteContext, OAuthStartTarget,
};
use crate::oauth_state::OAuthOperation;
use crate::{error::AuthError, idp_registry, oauth_state::OAuthState};
use axum::{
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use axum_valid::Valid;
use iam_application::command::{
    provider::{GetProviderTokenCommand, RevokeProviderTokenCommand},
    registration::CheckUsernameCommand,
    resend_verification_email::ResendVerificationEmailCommand,
    token::GetJwksCommand,
    verify_email::VerifyEmailCommand,
    CommandContext,
};
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::entity::{provider::Provider, token::JwkSet};
use rustycog::http::{AppState, AuthUser, ValidatedJson};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{debug, error};
use validator::Validate;

/// The provider's authorization response may include unrecognized extension
/// parameters (RFC 6749 §4.1.2). Only the declared fields reach the use case.
#[derive(Deserialize, Validate)]
pub struct OAuthCallbackQuery {
    #[validate(length(max = 1000, message = "Authorization code is too long"))]
    pub code: Option<String>,
    #[validate(length(max = 2000, message = "State parameter is too long"))]
    pub state: Option<String>,
    #[validate(length(max = 500, message = "Error message is too long"))]
    pub error: Option<String>,
    #[validate(length(max = 1000, message = "Error description is too long"))]
    pub error_description: Option<String>,
}

impl std::fmt::Debug for OAuthCallbackQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuthCallbackQuery([redacted])")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPath {
    pub provider_name: String,
}

fn parse_provider_slug(provider_name: &str, operation: &str) -> Result<Provider, AuthError> {
    Provider::parse_slug(provider_name).map_err(|_| AuthError::oauth_invalid_provider(operation))
}

fn require_registered_provider(
    idp: &IdpConfig,
    provider: &Provider,
    operation: &str,
) -> Result<(), AuthError> {
    if idp.has_connector(provider.as_str()) {
        Ok(())
    } else {
        Err(AuthError::oauth_connector_not_configured(operation))
    }
}

fn resolve_provider_redirect(
    idp: &IdpConfig,
    provider_name: &str,
    flow: IdpRedirectFlow,
    operation: &str,
) -> Result<(Provider, String), AuthError> {
    let provider = parse_provider_slug(provider_name, operation)?;
    let redirect_uri = idp_registry::redirect_uri_for(idp, provider.as_str(), flow)
        .ok_or_else(|| AuthError::oauth_connector_not_configured(operation))?;
    Ok((provider, redirect_uri))
}

pub(crate) async fn browser_oauth_start(
    idp: &IdpConfig,
    oauth: &OAuthRouteContext,
    provider_slug: &str,
    headers: &HeaderMap,
    flow: IdpRedirectFlow,
    browser_flow_hash: [u8; 32],
) -> Result<(HeaderMap, url::Url), AuthError> {
    let signup = flow == IdpRedirectFlow::Signup;
    let operation = if signup {
        "signup_start"
    } else {
        "login_start"
    };
    let (provider, redirect_uri) = resolve_provider_redirect(idp, provider_slug, flow, operation)?;
    let oauth_state = if signup {
        OAuthState::new_signup(provider.as_str())
    } else {
        OAuthState::new_login(provider.as_str())
    };
    let encoded_state = oauth_state
        .encode()
        .map_err(|_| AuthError::oauth_state_encoding_failed(operation))?;
    let (nonce, cookies) = oauth
        .browser
        .login_binding(&oauth_state, &encoded_state, headers)
        .map_err(|_| AuthError::oauth_invalid_state(operation))?;
    let pkce_required = idp
        .connector(provider.as_str())
        .is_some_and(|cfg| cfg.pkce_supported);
    let begun = oauth
        .begin(
            &oauth_state,
            &encoded_state,
            &nonce,
            OAuthStartTarget {
                provider: provider.clone(),
                redirect_uri: redirect_uri.clone(),
                pkce_required,
            },
            Some(browser_flow_hash),
        )
        .await?;
    let base_auth_url = oauth
        .use_case
        .generate_start_url(provider, redirect_uri, encoded_state.clone(), &begun)
        .await
        .map_err(|_| AuthError::oauth_url_generation_failed(operation))?;
    let mut url =
        url::Url::parse(&base_auth_url).map_err(|_| AuthError::oauth_invalid_url(operation))?;
    oauth.browser.validate_authorization_url(&url)?;
    validate_authorization_pkce(&url, &begun)?;
    replace_oauth_state(&mut url, &encoded_state);
    Ok((cookies, url))
}

fn replace_oauth_state(url: &mut url::Url, state: &str) {
    let pairs: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| key != "state")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    url.query_pairs_mut()
        .extend_pairs(pairs)
        .append_pair("state", state);
}

/// Consume the browser-bound provider callback for sign-in or linking.
///
/// # Errors
///
/// Returns [`AuthError`] when the provider, redirect or signed transaction is invalid.
pub async fn oauth_callback(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Path(provider_path): Path<ProviderPath>,
    Valid(Query(query)): Valid<Query<OAuthCallbackQuery>>,
    request: Request,
) -> Result<Response, AuthError> {
    let (request, _) = request.into_parts();
    let (provider, redirect_uri) = resolve_provider_redirect(
        &idp,
        &provider_path.provider_name,
        IdpRedirectFlow::Callback,
        "callback",
    )?;
    let state_param = query
        .state
        .as_deref()
        .ok_or_else(|| AuthError::oauth_missing_state("callback"))?;
    let consumed = oauth
        .consume_callback(
            state_param,
            &request.headers,
            provider,
            redirect_uri,
            CallbackIntent::LoginOrLink,
        )
        .await?;
    if matches!(consumed.operation(), OAuthOperation::Link { .. }) {
        return Ok(
            crate::browser_session::link::callback(&request, &oauth, &consumed, &query)
                .await
                .unwrap_or_else(IntoResponse::into_response),
        );
    }
    let flow_hash = consumed
        .browser_flow_hash()
        .ok_or_else(|| AuthError::oauth_invalid_state("callback"))?;
    let mut response =
        crate::browser_session::provider::callback(&request, &oauth, &consumed, flow_hash, &query)
            .await
            .unwrap_or_else(IntoResponse::into_response);
    if consumed.provider().as_str() != "github" {
        crate::oauth_browser::clear_login_binding(state_param, response.headers_mut());
    }
    Ok(response)
}

/// Consume only the dedicated signed Test intention, including provider errors.
///
/// # Errors
/// Rejects invalid state, wrong redirect, provider mismatch or replay.
pub async fn oauth_test_callback(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Path(provider_path): Path<ProviderPath>,
    Valid(Query(query)): Valid<Query<OAuthCallbackQuery>>,
    request: Request,
) -> Result<Response, AuthError> {
    let (request, _) = request.into_parts();
    let operation = "test_callback";
    let (provider, redirect) = resolve_provider_redirect(
        &idp,
        &provider_path.provider_name,
        IdpRedirectFlow::Test,
        operation,
    )?;
    let state = query
        .state
        .as_deref()
        .ok_or_else(|| AuthError::oauth_missing_state(operation))?;
    let consumed = oauth
        .consume_callback(
            state,
            &request.headers,
            provider,
            redirect,
            CallbackIntent::Test,
        )
        .await?;
    Ok(
        crate::browser_session::work_test::callback(&request, &oauth, &consumed, &query)
            .await
            .unwrap_or_else(IntoResponse::into_response),
    )
}

/// Consume a Signup-only callback and return a browser-bound preparation.
///
/// # Errors
///
/// Refuses invalid bindings, failed provider completion, and ineligible Signup.
pub async fn oauth_signup_callback(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Path(provider_path): Path<ProviderPath>,
    Valid(Query(query)): Valid<Query<OAuthCallbackQuery>>,
    request: Request,
) -> Result<Response, AuthError> {
    let (request, _) = request.into_parts();
    let operation = "signup_callback";
    let (provider, redirect) = resolve_provider_redirect(
        &idp,
        &provider_path.provider_name,
        IdpRedirectFlow::Signup,
        operation,
    )?;
    if provider.as_str() != "github" {
        let path = request.uri.path();
        if request.method != axum::http::Method::GET
            || path.strip_prefix("/iam").unwrap_or(path)
                != format!("/api/auth/{}/signup-callback", provider.as_str())
        {
            return Err(AuthError::oauth_invalid_state(operation));
        }
    }
    let signed = query
        .state
        .as_deref()
        .ok_or_else(|| AuthError::oauth_missing_state(operation))?;
    let consumed = oauth
        .consume_callback(
            signed,
            &request.headers,
            provider,
            redirect,
            CallbackIntent::Signup,
        )
        .await?;
    let flow_hash = consumed
        .browser_flow_hash()
        .ok_or_else(|| AuthError::oauth_invalid_state(operation))?;
    if consumed.provider().as_str() != "github" {
        return Ok(crate::browser_session::enterprise_signup::callback(
            &request, &oauth, &consumed, &query,
        )
        .await
        .unwrap_or_else(IntoResponse::into_response));
    }
    Ok(crate::browser_session::github_signup::callback(
        &request, &oauth, &consumed, flow_hash, &query,
    )
    .await
    .unwrap_or_else(IntoResponse::into_response))
}

#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct VerifyEmailQuery {
    #[validate(custom(
        function = "crate::validation::validate_email_format",
        message = "Invalid email format"
    ))]
    pub email: String,
    #[validate(custom(
        function = "crate::validation::validate_verification_token",
        message = "Invalid verification token format"
    ))]
    pub token: String,
}

impl std::fmt::Debug for VerifyEmailQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifyEmailQuery").finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ResendVerificationEmailRequest {
    #[validate(custom(
        function = "crate::validation::validate_email_format",
        message = "Invalid email format"
    ))]
    pub email: String,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub message: String,
}

/// Verify an email address using its delivery token via `GET` query (legacy in-flight links).
///
/// # Errors
///
/// Returns [`AuthError`] if verification fails.
pub async fn verify_email(
    State(state): State<AppState>,
    Valid(Query(request)): Valid<Query<VerifyEmailQuery>>,
) -> Result<Json<SuccessResponse>, AuthError> {
    execute_verify_email(&state, request).await
}

/// Verify an email address using its delivery token via `POST` JSON body (avoids URL/log leakage).
///
/// # Errors
///
/// Returns [`AuthError`] if verification fails.
pub async fn verify_email_post(
    State(state): State<AppState>,
    ValidatedJson(request): ValidatedJson<VerifyEmailQuery>,
) -> Result<Json<SuccessResponse>, AuthError> {
    execute_verify_email(&state, request).await
}

async fn execute_verify_email(
    state: &AppState,
    request: VerifyEmailQuery,
) -> Result<Json<SuccessResponse>, AuthError> {
    let context =
        CommandContext::new().with_metadata("operation".to_string(), "verify_email".to_string());
    let command = VerifyEmailCommand::new(request.email, request.token);
    let response = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| {
            error!("Email verification failed");
            AuthError::verification_failed(&e)
        })?;
    Ok(Json(SuccessResponse {
        message: response.message,
    }))
}

/// Request another verification email without revealing account existence.
pub async fn resend_verification_email(
    State(state): State<AppState>,
    ValidatedJson(request): ValidatedJson<ResendVerificationEmailRequest>,
) -> Json<SuccessResponse> {
    let context = CommandContext::new().with_metadata(
        "operation".to_string(),
        "resend_verification_email".to_string(),
    );
    let command = ResendVerificationEmailCommand::new(request.email);
    if let Ok(response) = state.command_service.execute(command, context).await {
        Json(SuccessResponse {
            message: response.message,
        })
    } else {
        debug!("Resend verification failed");
        Json(SuccessResponse {
            message:
                "If your email is registered and unverified, a verification email has been sent."
                    .to_string(),
        })
    }
}

/// Return IAM's published JWT verification keys.
///
/// # Errors
///
/// Returns [`AuthError`] when the JWKS cannot be loaded.
pub async fn jwks(State(state): State<AppState>) -> Result<Json<JwkSet>, AuthError> {
    let context =
        CommandContext::new().with_metadata("operation".to_string(), "get_jwks".to_string());
    let jwks = state
        .command_service
        .execute(GetJwksCommand::new(), context)
        .await
        .map_err(|_| {
            error!("Failed to get JWKS");
            AuthError::oauth_url_generation_failed("get_jwks")
        })?;
    Ok(Json(jwks))
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CheckUsernameQuery {
    #[validate(length(
        min = 3,
        max = 50,
        message = "Username must be between 3 and 50 characters"
    ))]
    #[validate(custom(
        function = "crate::validation::validate_username",
        message = "Username can only contain letters, numbers, underscores, and hyphens"
    ))]
    pub username: String,
}

#[derive(Debug, Serialize)]
pub struct CheckUsernameResponse {
    pub available: bool,
    pub suggestions: Vec<String>,
}

/// Check whether a username is available.
///
/// # Errors
///
/// Returns [`AuthError`] when the username check fails.
pub async fn check_username(
    State(state): State<AppState>,
    Valid(Query(query)): Valid<Query<CheckUsernameQuery>>,
) -> Result<Json<CheckUsernameResponse>, AuthError> {
    let context = CommandContext::new()
        .with_metadata("operation".to_string(), "check_username".to_string())
        .with_metadata("username".to_string(), query.username.clone());
    let command = CheckUsernameCommand::new(query.username);
    let response = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| {
            error!("Username check failed");
            AuthError::username_check_failed(&e)
        })?;
    Ok(Json(CheckUsernameResponse {
        available: response.available,
        suggestions: response.suggestions.unwrap_or_default(),
    }))
}

#[derive(Serialize)]
pub struct InternalProviderTokenResponse {
    pub access_token: String,
    pub expires_in: Option<u64>,
}

impl std::fmt::Debug for InternalProviderTokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InternalProviderTokenResponse([redacted])")
    }
}

fn require_provider_capability(headers: &HeaderMap, operation: &str) -> Result<(), AuthError> {
    crate::rate_limit::require_internal_service_token(headers).map_err(|_| AuthError::OAuth {
        operation: operation.to_string(),
        error_code: "forbidden".to_string(),
        message: "internal service token required".to_string(),
        status: StatusCode::FORBIDDEN,
    })
}

/// Return a provider credential to an authorized internal caller.
///
/// # Errors
///
/// Returns [`AuthError`] if the internal capability, provider or credential is unavailable.
pub async fn internal_provider_token(
    State(state): State<AppState>,
    Extension(idp): Extension<Arc<IdpConfig>>,
    Path(provider_path): Path<ProviderPath>,
    admitted: Option<Extension<crate::MtlsAdmitted>>,
    headers: HeaderMap,
    auth_user: AuthUser,
) -> Result<Json<InternalProviderTokenResponse>, AuthError> {
    if admitted.is_none() {
        require_provider_capability(&headers, "internal_token")?;
    }
    let provider = parse_provider_slug(&provider_path.provider_name, "internal_token")?;
    require_registered_provider(&idp, &provider, "internal_token")?;
    let slug = provider.as_str().to_string();
    let context = CommandContext::new()
        .with_user_id(auth_user.user_id)
        .with_metadata(
            "operation".to_string(),
            "internal_provider_token".to_string(),
        )
        .with_metadata("provider".to_string(), slug.clone());
    let command = GetProviderTokenCommand::new(auth_user.user_id, provider);
    let result = state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| {
            error!("Failed to get provider token");
            AuthError::provider_token_failed(&e, &slug)
        })?;
    Ok(Json(InternalProviderTokenResponse {
        access_token: result.access_token,
        expires_in: result.expires_in,
    }))
}

#[derive(Debug, Serialize)]
pub struct RevokeProviderTokenResponse {
    pub message: String,
}

/// Revoke a stored provider credential.
///
/// # Errors
///
/// Returns [`AuthError`] if the internal capability, provider or revocation fails.
pub async fn revoke_provider_token(
    State(state): State<AppState>,
    Extension(idp): Extension<Arc<IdpConfig>>,
    Path(provider_path): Path<ProviderPath>,
    admitted: Option<Extension<crate::MtlsAdmitted>>,
    headers: HeaderMap,
    auth_user: AuthUser,
) -> Result<Json<RevokeProviderTokenResponse>, AuthError> {
    if admitted.is_none() {
        require_provider_capability(&headers, "revoke_provider_token")?;
    }
    let provider = parse_provider_slug(&provider_path.provider_name, "revoke_provider_token")?;
    require_registered_provider(&idp, &provider, "revoke_provider_token")?;
    let slug = provider.as_str().to_string();
    let context = CommandContext::new()
        .with_user_id(auth_user.user_id)
        .with_metadata("operation".to_string(), "revoke_provider_token".to_string())
        .with_metadata("provider".to_string(), slug.clone());
    let command = RevokeProviderTokenCommand::new(auth_user.user_id, provider);
    state
        .command_service
        .execute(command, context)
        .await
        .map_err(|e| {
            error!("Failed to revoke provider token");
            AuthError::provider_token_failed(&e, &slug)
        })?;
    Ok(Json(RevokeProviderTokenResponse {
        message: format!("Provider {slug} token revoked successfully"),
    }))
}

#[cfg(test)]
mod tests {
    use super::{InternalProviderTokenResponse, OAuthCallbackQuery};

    #[test]
    fn callback_ignores_response_extensions_and_rejects_repeated_state() {
        let parse = |uri: &str| {
            axum::extract::Query::<OAuthCallbackQuery>::try_from_uri(&uri.parse().unwrap())
        };
        let axum::extract::Query(query) =
            parse("/callback?state=bound&code=ok&extension=x").unwrap();
        assert_eq!(query.state.as_deref(), Some("bound"));
        assert_eq!(query.code.as_deref(), Some("ok"));
        assert!(parse("/callback?state=first&state=second&code=ok").is_err());
    }

    #[test]
    fn debug_omits_external_provider_credentials() {
        let query = OAuthCallbackQuery {
            code: Some("secret-code".into()),
            state: Some("secret-state".into()),
            error: None,
            error_description: None,
        };
        let token = InternalProviderTokenResponse {
            access_token: "secret-access-token".into(),
            expires_in: None,
        };
        assert_eq!(format!("{query:?}"), "OAuthCallbackQuery([redacted])");
        assert_eq!(
            format!("{token:?}"),
            "InternalProviderTokenResponse([redacted])"
        );
    }

    #[tokio::test]
    async fn verify_email_post_and_get_dispatch_and_redact_query_debug() {
        use super::{verify_email, verify_email_post, VerifyEmailQuery};
        use axum::extract::{Query, State};
        use axum_valid::Valid;
        use rustycog::command::{CommandRegistry, GenericCommandService};
        use rustycog::http::{AppState, UserIdExtractor, ValidatedJson};
        use rustycog::permission::InMemoryPermissionChecker;
        use std::sync::Arc;

        let state = State(AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            UserIdExtractor::from_resolved_secret("iam-verify-post-test").unwrap(),
            Arc::new(InMemoryPermissionChecker::new()),
        ));
        let query = VerifyEmailQuery {
            email: "user@example.com".into(),
            token: "secret-verify-token".into(),
        };
        assert!(!format!("{query:?}").contains("secret-verify-token"));

        assert!(verify_email_post(state.clone(), ValidatedJson(query))
            .await
            .is_err());
        let query2 = VerifyEmailQuery {
            email: "user@example.com".into(),
            token: "secret-verify-token-2".into(),
        };
        assert!(verify_email(state, Valid(Query(query2))).await.is_err());
    }
}
