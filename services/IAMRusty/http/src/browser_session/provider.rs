//! Browser delivery for the existing GitHub callback; OAuth never issues a session here.

use super::{
    browser_body, consume, cookies, finalized, guard::BrowserHttpContext, object_body, unavailable,
    writer_budget, BrowserOperation, BrowserRejection, BrowserSessionError, BrowserSessionUseCase,
    EmptyBody,
};
use crate::{
    handlers::auth::{public_oauth_start, OAuthCallbackQuery},
    oauth_browser::OAuthRouteContext,
};
use axum::{
    body::Bytes,
    extract::{Request, State},
    http::{request::Parts, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_application::usecase::oauth::OAuthError;
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::{
    entity::oauth_transaction::ConsumedOAuthTransaction, error::DomainError,
    port::browser_session::BrowserProviderResult,
};
use rustycog::http::AppState;
use serde::Deserialize;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    return_to: Option<String>,
}

pub(super) async fn start(
    State(state): State<AppState>,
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
    let grant = consume(service, &headers, BrowserOperation::GithubStart).await?;
    let flow_hash = service
        .start_github(&grant, body.return_to.as_deref())
        .await?;
    let (cookie_headers, authorization_url) = public_oauth_start(
        state,
        &idp,
        &oauth,
        "github",
        &headers,
        IdpRedirectFlow::Callback,
        Some(flow_hash),
    )
    .await
    .map_err(|_| unavailable())?;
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
    let grant = consume(service, headers, BrowserOperation::Complete).await?;
    let result = writer_budget(service.store.finish_github(&grant)).await?;
    finalized(service, state, result).await
}

pub(crate) async fn callback(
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
    if consumed.provider().as_str() != "github" || !context.accepts_transport(&request.extensions) {
        return Err(unavailable());
    }
    let headers = &request.headers;
    cookies::validate(headers)?;
    let reference = cookies::read(headers, cookies::ReferenceKind::Pending)?
        .ok_or(BrowserSessionError::FlowUnavailable)?;
    let store = &context.service.store;
    tokio::time::timeout(Duration::from_secs(30), async {
        writer_budget(store.check_github_callback(&reference, flow_hash)).await?;
        let result = provider_result(oauth, consumed, query).await;
        writer_budget(store.record_github_callback(flow_hash, result)).await
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(Redirect::to("/login/complete").into_response())
}

async fn provider_result(
    oauth: &OAuthRouteContext,
    consumed: &ConsumedOAuthTransaction,
    query: &OAuthCallbackQuery,
) -> BrowserProviderResult {
    if let Some(error) = &query.error {
        return if error == "access_denied" {
            BrowserProviderResult::Cancelled
        } else {
            BrowserProviderResult::Rejected
        };
    }
    let Some(code) = query
        .code
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    else {
        return BrowserProviderResult::Rejected;
    };
    match oauth.use_case.prepare_linked_login(code, consumed).await {
        Ok(account) => BrowserProviderResult::Linked {
            user_id: account.user.id,
            auth_epoch: account.user.auth_epoch,
            subject: account.provider_subject,
        },
        Err(error) => provider_failure(error),
    }
}

fn provider_failure(error: OAuthError) -> BrowserProviderResult {
    match error {
        OAuthError::DomainError(
            DomainError::RepositoryError(_) | DomainError::ConnectorNotConfigured(_),
        ) => BrowserProviderResult::Unavailable,
        _ => BrowserProviderResult::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_lookup_failure_is_not_an_identity_rejection() {
        assert!(matches!(
            provider_failure(DomainError::RepositoryError("fixture failure".into()).into()),
            BrowserProviderResult::Unavailable
        ));
        assert!(matches!(
            provider_failure(DomainError::UserNotFound.into()),
            BrowserProviderResult::Rejected
        ));
    }
}
