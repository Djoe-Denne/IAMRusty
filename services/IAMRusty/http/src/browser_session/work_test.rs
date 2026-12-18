//! No login, identity import or session issuance on this callback.
use super::{
    browser_body, cookies, link, object_body, request_proof, unavailable, BrowserHttpContext,
    BrowserOperation, BrowserRejection,
};
use crate::{
    handlers::auth::OAuthCallbackQuery,
    idp_registry,
    oauth_browser::{OAuthRouteContext, OAuthStartTarget},
    oauth_state::{OAuthOperation, OAuthState},
};
use axum::{
    extract::Request,
    http::request::Parts,
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::{
    entity::oauth_transaction::ConsumedOAuthTransaction, port::browser_link::BrowserLinkError,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestRequest {
    test_id: Uuid,
}

pub(super) async fn start(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    let TestRequest { test_id } = object_body(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::EnterpriseTestStart)?;
    let ticket = service.start_work_test(&reference, proof, test_id).await?;
    let provider = ticket.provider;
    let redirect = idp_registry::redirect_uri_for(&idp, provider.as_str(), IdpRedirectFlow::Test)
        .ok_or_else(unavailable)?;
    let state = OAuthState {
        operation: OAuthOperation::Test { test_id },
        exp: ticket.expires_at,
        ..OAuthState::new_login(provider.as_str())
    };
    let encoded = state.encode().map_err(|_| unavailable())?;
    let nonce = oauth
        .browser
        .start_nonce(&headers)
        .map_err(|_| unavailable())?;
    let begun = oauth
        .begin(
            &state,
            &encoded,
            &nonce,
            OAuthStartTarget {
                provider: provider.clone(),
                redirect_uri: redirect.clone(),
                pkce_required: true,
            },
            Some(ticket.binding),
        )
        .await
        .map_err(|_| unavailable())?;
    let url = link::authorization_url(&oauth, provider, redirect, &encoded, &begun).await?;
    let cookies = oauth
        .browser
        .cookie_headers(&nonce)
        .map_err(|_| unavailable())?;
    Ok((cookies, Json(json!({"authorization_url":url.as_str()}))).into_response())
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
    if !context.enterprise_sign_in() || !context.accepts_transport(&request.extensions) {
        return Err(unavailable());
    }
    cookies::validate(&request.headers)?;
    let reference = cookies::read(&request.headers, cookies::ReferenceKind::Session)?
        .ok_or(BrowserLinkError::SessionUnavailable)?;
    let code = query.code.as_deref().filter(|_| query.error.is_none());
    context
        .service
        .complete_work_test(&reference, consumed, oauth.use_case.as_ref(), code)
        .await?;
    Ok(Redirect::to("/work-connections/test/complete").into_response())
}
