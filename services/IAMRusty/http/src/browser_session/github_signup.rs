//! Browser-only Signup delivery. No legacy preparation handle crosses HTTP.
use super::{
    browser_body, cookies, finalized, object_body, request_proof, unavailable, BrowserHttpContext,
    BrowserOperation, BrowserRejection, BrowserSessionError, EmptyBody,
};
use crate::{
    handlers::auth::{public_oauth_start, OAuthCallbackQuery},
    oauth_browser::OAuthRouteContext,
};
use axum::{
    extract::{Request, State},
    http::request::Parts,
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_application::usecase::browser_session::BrowserGithubSignupCallback;
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use rustycog::http::AppState;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    return_to: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmBody {
    username: String,
    email: Option<String>,
}

pub(super) async fn start(
    State(state): State<AppState>,
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    let body: StartBody = object_body(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubSignupStart)?;
    let binding = service
        .start_github_signup(&reference, proof, body.return_to.as_deref())
        .await?;
    let (cookies, authorization) = public_oauth_start(
        state,
        &idp,
        &oauth,
        "github",
        &headers,
        IdpRedirectFlow::Signup,
        Some(binding),
    )
    .await
    .map_err(|_| unavailable())?;
    if authorization.scheme() != "https" {
        return Err(unavailable());
    }
    Ok((
        cookies,
        Json(json!({"authorization_url": authorization.as_str()})),
    )
        .into_response())
}

pub(super) async fn complete(
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    object_body::<EmptyBody>(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubSignupComplete)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| BrowserSessionError::FlowUnavailable)?;
    let result = service
        .complete_github_signup(&reference, proof, browser_hash)
        .await?;
    Ok(Json(json!({
        "state":"signup_required", "username_suggestion": result.username_suggestion,
        "email_required":result.email.is_none(), "email":result.email,
    }))
    .into_response())
}

pub(super) async fn confirm(
    State(state): State<AppState>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    let body: ConfirmBody = object_body(&body)?;
    if let Some(email) = &body.email {
        crate::validation::validate_email_format(email).map_err(|_| super::invalid_request())?;
    }
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubSignupConfirm)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| BrowserSessionError::FlowUnavailable)?;
    finalized(
        service
            .confirm_github_signup(
                &state.command_service,
                &reference,
                proof,
                browser_hash,
                body.username,
                body.email,
            )
            .await?,
    )
}

pub async fn callback(
    request: &Parts,
    oauth: &OAuthRouteContext,
    consumed: &ConsumedOAuthTransaction,
    flow_hash: [u8; 32],
    query: &OAuthCallbackQuery,
) -> Result<Response, BrowserRejection> {
    let context = request
        .extensions
        .get::<Option<Arc<BrowserHttpContext>>>()
        .and_then(Option::as_ref)
        .ok_or_else(unavailable)?;
    if !context.accepts_transport(&request.extensions) {
        return Err(unavailable());
    }
    cookies::validate(&request.headers)?;
    let reference = cookies::read(&request.headers, cookies::ReferenceKind::Pending)?
        .ok_or(BrowserSessionError::FlowUnavailable)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&request.headers)
        .map_err(|_| BrowserSessionError::FlowUnavailable)?;
    context
        .service
        .github_signup_callback(
            oauth.use_case.as_ref(),
            &BrowserGithubSignupCallback {
                reference: &reference,
                flow_hash,
                consumed,
                browser_hash,
                code: query.code.as_deref(),
                error: query.error.as_deref(),
            },
        )
        .await?;
    Ok(Redirect::to("/signup/complete").into_response())
}
