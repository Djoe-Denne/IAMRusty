//! Established-session Link delivery. Only CONFIRM writes business rows.
use super::{
    browser_body, cookies, object_body, request_proof, unavailable, BrowserHttpContext,
    BrowserOperation, BrowserRejection, BrowserSessionError, EmptyBody,
};
use crate::{
    handlers::auth::OAuthCallbackQuery,
    idp_registry,
    oauth_browser::{OAuthRouteContext, OAuthStartTarget},
    oauth_state::OAuthState,
};
use axum::{
    extract::Request,
    http::{request::Parts, HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Extension, Json,
};
use iam_application::usecase::browser_session::BrowserSessionUseCase;
use iam_configuration::{IdpConfig, IdpRedirectFlow};
use iam_domain::{
    entity::oauth_transaction::ConsumedOAuthTransaction,
    port::browser_link::{BrowserLinkError, BrowserLinkStart},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;

impl From<BrowserLinkError> for BrowserRejection {
    fn from(error: BrowserLinkError) -> Self {
        use BrowserLinkError as E;
        match error {
            E::SessionUnavailable => Self(StatusCode::UNAUTHORIZED, "session_unavailable"),
            E::ReauthenticationRequired => Self(StatusCode::CONFLICT, "reauthentication_required"),
            E::VerifiedAddressRequired => Self(StatusCode::CONFLICT, "verified_address_required"),
            E::FlowUnavailable => Self(StatusCode::CONFLICT, "flow_unavailable"),
            E::ProviderAlreadyLinked => Self(StatusCode::CONFLICT, "provider_already_linked"),
            E::ProviderEmailConflict => Self(StatusCode::CONFLICT, "provider_email_conflict"),
            E::InvalidRequest => Self(StatusCode::BAD_REQUEST, "invalid_request"),
            E::Unavailable => unavailable(),
        }
    }
}

pub(super) async fn start(
    Extension(idp): Extension<Arc<IdpConfig>>,
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    object_body::<EmptyBody>(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubLinkStart)?;
    let start = service.start_link(&reference, proof).await?;
    let (cookies, url) = authorize(service, &idp, &oauth, &headers, &reference, &start).await?;
    Ok((cookies, Json(json!({"authorization_url":url.as_str()}))).into_response())
}

async fn authorize(
    service: &BrowserSessionUseCase,
    idp: &IdpConfig,
    oauth: &OAuthRouteContext,
    headers: &HeaderMap,
    reference: &str,
    start: &BrowserLinkStart,
) -> Result<(HeaderMap, url::Url), BrowserRejection> {
    let provider = "github".parse().map_err(|_| unavailable())?;
    let redirect = idp_registry::redirect_uri_for(idp, "github", IdpRedirectFlow::Callback)
        .ok_or_else(unavailable)?;
    let state = OAuthState::new_link(start.user_id, "github");
    let encoded = state.encode().map_err(|_| unavailable())?;
    let nonce = oauth
        .browser
        .start_nonce(headers)
        .map_err(|_| unavailable())?;
    let begun = oauth
        .begin(
            &state,
            &encoded,
            &nonce,
            OAuthStartTarget {
                provider,
                redirect_uri: redirect.clone(),
                pkce_required: idp
                    .connector("github")
                    .is_some_and(|cfg| cfg.pkce_supported),
            },
            None,
        )
        .await
        .map_err(|_| unavailable())?;
    // Promotion and binding commit before the URL (or nonce cookie) is exposed.
    service
        .bind_link(reference, start, Sha256::digest(encoded.as_bytes()).into())
        .await?;
    let url = authorization_url(oauth, redirect, &encoded, &begun).await?;
    let cookies = oauth
        .browser
        .cookie_headers(&nonce)
        .map_err(|_| unavailable())?;
    Ok((cookies, url))
}

async fn authorization_url(
    oauth: &OAuthRouteContext,
    redirect: String,
    encoded: &str,
    begun: &iam_domain::entity::oauth_transaction::BegunOAuthTransaction,
) -> Result<url::Url, BrowserRejection> {
    let provider = "github".parse().map_err(|_| unavailable())?;
    let value = oauth
        .use_case
        .generate_start_url(provider, redirect, encoded.to_owned(), begun)
        .await
        .map_err(|_| unavailable())?;
    let mut url = url::Url::parse(&value).map_err(|_| unavailable())?;
    oauth
        .browser
        .validate_authorization_url(&url)
        .map_err(|_| unavailable())?;
    crate::oauth_browser::validate_authorization_pkce(&url, begun).map_err(|_| unavailable())?;
    if url.scheme() != "https" {
        return Err(unavailable());
    }
    let pairs: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| key != "state")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(pairs)
        .append_pair("state", encoded);
    Ok(url)
}

pub(super) async fn complete(
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    object_body::<EmptyBody>(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubLinkComplete)?;
    let hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| BrowserLinkError::FlowUnavailable)?;
    let preview = service.preview_link(&reference, proof, hash).await?;
    Ok(Json(
        json!({"state":"link_confirmation_required","provider":"github",
        "provider_login":preview.provider_login,"email":preview.email}),
    )
    .into_response())
}

pub(super) async fn confirm(
    Extension(oauth): Extension<Arc<OAuthRouteContext>>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.as_ref().ok_or_else(unavailable)?.service;
    let (headers, body) = browser_body(request).await?;
    object_body::<EmptyBody>(&body)?;
    let (reference, proof) = request_proof(&headers, BrowserOperation::GithubLinkConfirm)?;
    let hash = oauth
        .confirmation_browser_hash(&headers)
        .map_err(|_| BrowserLinkError::FlowUnavailable)?;
    service.confirm_link(&reference, proof, hash).await?;
    Ok(Json(json!({"state":"linked","provider":"github"})).into_response())
}

pub async fn callback(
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
    if !context.accepts_transport(&request.extensions) {
        return Err(unavailable());
    }
    cookies::validate(&request.headers)?;
    let reference = cookies::read(&request.headers, cookies::ReferenceKind::Session)?
        .ok_or(BrowserLinkError::SessionUnavailable)?;
    let hash = oauth
        .confirmation_browser_hash(&request.headers)
        .map_err(|_| BrowserLinkError::FlowUnavailable)?;
    if let Some(error) = query.error.as_deref() {
        return Err(if error == "access_denied" {
            BrowserSessionError::ProviderCancelled
        } else {
            BrowserSessionError::ProviderAuthenticationFailed
        }
        .into());
    }
    let code = query
        .code
        .as_deref()
        .filter(|code| !code.trim().is_empty())
        .ok_or(BrowserSessionError::ProviderAuthenticationFailed)?;
    let authentication = oauth
        .use_case
        .authenticate_browser_link(code, consumed)
        .await
        .map_err(|_| unavailable())?;
    match context
        .service
        .prepare_link(&reference, consumed, hash, authentication)
        .await
    {
        Ok(())
        | Err(BrowserLinkError::ProviderAlreadyLinked | BrowserLinkError::ProviderEmailConflict) => {
            // These conflicts are committed private outcomes, read by COMPLETE.
            Ok(Redirect::to("/account/settings").into_response())
        }
        Err(error) => Err(error.into()),
    }
}
