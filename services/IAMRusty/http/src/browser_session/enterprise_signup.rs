//! Proof-bound enterprise Signup. Never infer intent from a Login result.
use super::{
    browser_body, cookies, finalized, invalid_request, object_body, request_proof, unavailable,
    BrowserHttpContext, BrowserOperation as Operation, BrowserRejection,
    BrowserSessionError as Error, EmptyBody, ReferenceKind,
};
use crate::{
    handlers::auth::{browser_oauth_start, OAuthCallbackQuery},
    oauth_browser::OAuthRouteContext,
};
use axum::{
    extract::{Request, State},
    http::{request::Parts, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_application::usecase::browser_session::{BrowserSessionUseCase, EnterpriseSignupCallback};
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use rustycog::http::AppState;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    entry: String,
    connection_id: Uuid,
    return_to: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    username: String,
    email: Option<String>,
}

async fn anonymous(
    headers: &HeaderMap,
    service: &BrowserSessionUseCase,
) -> Result<(), BrowserRejection> {
    if let Some(reference) = cookies::read(headers, ReferenceKind::Session)? {
        service.require_inactive_signup_session(&reference).await?;
    }
    Ok(())
}

pub(super) async fn operation(
    name: &str,
    headers: &HeaderMap,
    service: &BrowserSessionUseCase,
) -> Result<Operation, BrowserRejection> {
    let operation = match name {
        "enterprise_signup_start" => Operation::EnterpriseSignupStart,
        "enterprise_signup_complete" => Operation::EnterpriseSignupComplete,
        "enterprise_signup_confirm" => Operation::EnterpriseSignupConfirm,
        "enterprise_signup_cancel" => Operation::EnterpriseSignupCancel,
        _ => return Err(invalid_request()),
    };
    anonymous(headers, service).await?;
    Ok(operation)
}

pub(super) async fn start(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, bytes) = browser_body(request).await?;
    anonymous(&headers, service).await?;
    let body: Start = object_body(&bytes)?;
    let (reference, proof) = request_proof(&headers, Operation::EnterpriseSignupStart)?;
    let started = service
        .start_enterprise_signup(
            &reference,
            proof,
            &body.entry,
            body.connection_id,
            body.return_to.as_deref(),
        )
        .await?;
    let (cookies, authorization) = browser_oauth_start(
        &idp,
        &oauth,
        started.provider.as_str(),
        &headers,
        IdpRedirectFlow::Signup,
        started.flow_hash,
    )
    .await
    .map_err(|_| unavailable())?;
    if authorization.scheme() != "https" {
        return Err(unavailable());
    }
    service
        .check_enterprise_signup_start(&reference, &started)
        .await?;
    Ok((
        cookies,
        Json(json!({"authorization_url": authorization.as_str()})),
    )
        .into_response())
}

pub(crate) async fn callback(
    request: &Parts,
    oauth: &OAuthRouteContext,
    consumed: &ConsumedOAuthTransaction,
    query: &OAuthCallbackQuery,
) -> Result<Response, BrowserRejection> {
    let context = request
        .extensions
        .get::<Option<Arc<BrowserHttpContext>>>()
        .and_then(Option::as_ref)
        .ok_or_else(unavailable)?;
    if !context.enterprise_sign_in()
        || !context.accepts_transport(&request.extensions)
        || request.method != Method::GET
    {
        return Err(Error::FlowUnavailable.into());
    }
    anonymous(&request.headers, &context.service).await?;
    let reference =
        cookies::read(&request.headers, ReferenceKind::Pending)?.ok_or(Error::FlowUnavailable)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&request.headers)
        .map_err(|_| Error::FlowUnavailable)?;
    context
        .service
        .enterprise_signup_callback(
            oauth.use_case.as_ref(),
            EnterpriseSignupCallback {
                reference: &reference,
                consumed,
                browser_hash,
                code: query.code.as_deref(),
                error: query.error.as_deref(),
            },
        )
        .await?;
    Ok(Redirect::to("/signup/complete?method=work").into_response())
}

pub(super) async fn complete(
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, bytes) = browser_body(request).await?;
    anonymous(&headers, service).await?;
    object_body::<EmptyBody>(&bytes)?;
    let (reference, proof) = request_proof(&headers, Operation::EnterpriseSignupComplete)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| Error::FlowUnavailable)?;
    let result = service
        .complete_enterprise_signup(&reference, proof, browser_hash)
        .await?;
    Ok(Json(json!({
        "state":"signup_required", "username_suggestion":result.username_suggestion,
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
    let (headers, bytes) = browser_body(request).await?;
    anonymous(&headers, service).await?;
    let body: Confirm = object_body(&bytes)?;
    if let Some(email) = &body.email {
        crate::validation::validate_email_format(email).map_err(|_| invalid_request())?;
    }
    let (reference, proof) = request_proof(&headers, Operation::EnterpriseSignupConfirm)?;
    let browser_hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| Error::FlowUnavailable)?;
    finalized(
        service
            .confirm_enterprise_signup(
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

pub(super) async fn cancel(
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, bytes) = browser_body(request).await?;
    anonymous(&headers, service).await?;
    object_body::<EmptyBody>(&bytes)?;
    let (reference, proof) = request_proof(&headers, Operation::EnterpriseSignupCancel)?;
    service.cancel_enterprise_signup(&reference, proof).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
