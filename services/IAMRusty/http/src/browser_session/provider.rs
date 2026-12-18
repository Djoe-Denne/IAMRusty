//! Browser delivery for linked provider sign-in. Callbacks only stage results.

use super::{
    browser_body, cookies, finalize_attempt, guard::BrowserHttpContext, object_body, unavailable,
    BrowserOperation, BrowserRejection, BrowserSessionError, BrowserSessionUseCase, EmptyBody,
};
use crate::{
    handlers::auth::{browser_oauth_start, OAuthCallbackQuery},
    oauth_browser::OAuthRouteContext,
};
use axum::{
    body::Bytes,
    extract::{Request, State},
    http::{request::Parts, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_application::command::work_connection::discover_work_entry_connections;
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::entity::oauth_transaction::ConsumedOAuthTransaction;
use rustycog::http::AppState;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    return_to: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverEnterpriseBody {
    entry: String,
}

pub(super) async fn discover_enterprise(
    State(state): State<AppState>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let (_, bytes) = browser_body(request).await?;
    let body: DiscoverEnterpriseBody = object_body(&bytes)?;
    let connections = discover_work_entry_connections(&state.command_service, body.entry)
        .await
        .map_err(|_| unavailable())?;
    Ok(Json(json!({"connections": connections})).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartEnterpriseBody {
    entry: String,
    connection_id: Uuid,
    return_to: Option<String>,
}

pub(super) async fn start_enterprise(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let context = context.as_ref().ok_or_else(unavailable)?;
    let (headers, bytes) = browser_body(request).await?;
    let body: StartEnterpriseBody = object_body(&bytes)?;
    let (reference, proof) = super::request_proof(&headers, BrowserOperation::EnterpriseStart)?;
    let started = context
        .service
        .start_enterprise(
            &reference,
            proof,
            &body.entry,
            body.connection_id,
            body.return_to.as_deref(),
        )
        .await?;
    let (cookies, authorization_url) = browser_oauth_start(
        &idp,
        &oauth,
        started.provider.as_str(),
        &headers,
        IdpRedirectFlow::Callback,
        started.flow_hash,
    )
    .await
    .map_err(|_| unavailable())?;
    authorization_response(cookies, &authorization_url)
}

pub(super) async fn start(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    if request.method() != Method::POST {
        return Err(BrowserRejection(
            StatusCode::METHOD_NOT_ALLOWED,
            "invalid_request",
        ));
    }
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, bytes) = browser_body(request).await?;
    let body: StartBody = object_body(&bytes)?;
    let (reference, proof) = super::request_proof(&headers, BrowserOperation::GithubStart)?;
    let flow_hash = service
        .start_github(&reference, proof, body.return_to.as_deref())
        .await?;
    let (cookie_headers, authorization_url) = browser_oauth_start(
        &idp,
        &oauth,
        "github",
        &headers,
        IdpRedirectFlow::Callback,
        flow_hash,
    )
    .await
    .map_err(|_| unavailable())?;
    authorization_response(cookie_headers, &authorization_url)
}

fn authorization_response(
    cookie_headers: HeaderMap,
    authorization_url: &url::Url,
) -> Result<Response, BrowserRejection> {
    if authorization_url.scheme() != "https" {
        return Err(unavailable());
    }
    Ok((
        cookie_headers,
        Json(json!({"authorization_url": authorization_url.as_str()})),
    )
        .into_response())
}

pub(super) async fn complete(
    service: &BrowserSessionUseCase,
    state: &AppState,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, BrowserRejection> {
    object_body::<EmptyBody>(body)?;
    let (reference, proof) = super::request_proof(headers, BrowserOperation::Complete)?;
    let result = service
        .complete_github(&state.command_service, &reference, proof)
        .await?;
    finalize_attempt(result, Some(headers))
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
    let headers = &request.headers;
    cookies::validate(headers)?;
    let return_path = if consumed.provider().as_str() == "github" {
        let reference = cookies::read(headers, cookies::ReferenceKind::Pending)?
            .ok_or(BrowserSessionError::FlowUnavailable)?;
        context
            .service
            .github_callback(
                &reference,
                flow_hash,
                oauth.use_case.as_ref(),
                consumed,
                query.code.as_deref(),
                query.error.as_deref(),
            )
            .await?;
        "/login/complete"
    } else if context.enterprise_sign_in() {
        let reference = cookies::callback_attempt(headers, flow_hash)?;
        context
            .service
            .enterprise_callback(
                &reference,
                flow_hash,
                oauth.use_case.as_ref(),
                consumed,
                query.code.as_deref(),
                query.error.as_deref(),
            )
            .await?;
        "/login/complete?method=work"
    } else {
        return Err(BrowserSessionError::FlowUnavailable.into());
    };
    Ok(Redirect::to(return_path).into_response())
}
