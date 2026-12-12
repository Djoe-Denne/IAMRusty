//! HTTP delivery for the `WorkConnect` service.

use axum::{
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::{
    command::{CommandContext, CommandError, GenericCommandService},
    http::{AppState, RouteBuilder},
};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, LazyLock};
use work_connect_application::command::{
    BeginAuthorizationCommand, CompleteAuthenticationCommand, RedeemAuthorizationCodeCommand,
};
use work_connect_domain::{port::Evidence, Authorization, Failure};

/// Shared standalone and monolith prefix.
pub const SERVICE_PREFIX: &str = "/work-connect";

/// Public material only. Private protocol clients belong to application handlers.
pub struct Publication {
    /// Canonical external issuer.
    pub issuer: String,
    /// Public verification keys encoded as JSON.
    pub jwks: String,
}

struct Endpoints {
    commands: Arc<GenericCommandService>,
    slug: String,
    publication: Publication,
    cookie: String,
    form: String,
    origin: String,
}

/// Create only the explicitly registered instance routes.
pub fn create_router(state: AppState, entries: Vec<(String, Publication)>, origin: &str) -> Router {
    let commands = state.command_service.clone();
    let mut router = RouteBuilder::new(state).health_check().into_router();
    for (slug, publication) in entries {
        let instance = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .route("/ldap", post(ldap))
            .layer(DefaultBodyLimit::max(8192))
            .route("/acs", post(acs).layer(DefaultBodyLimit::max(512 * 1024)))
            .layer(middleware::from_fn(private_response))
            .with_state(Arc::new(Endpoints {
                commands: commands.clone(),
                slug: slug.clone(),
                publication,
                origin: origin.to_owned(),
                cookie: format!("__Host-work-{slug}"),
                form: include_str!("directory.html").replace("{{connection}}", &slug),
            }));
        router = router.nest(&format!("/{slug}"), instance);
    }
    router
}

/// Attach service readiness and the same externally visible paths as the monolith.
pub fn create_prefixed_router(router: Router, probe: Arc<ReadinessProbe>) -> Router {
    Router::new().nest(SERVICE_PREFIX, attach_ready(router, probe))
}

async fn private_response(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, POLICY.clone());
    response
}

static POLICY: LazyLock<HeaderValue> = LazyLock::new(|| {
    let html = include_str!("directory.html");
    let script = html
        .split_once("<script>")
        .and_then(|(_, s)| s.split_once("</script>"))
        .map_or("", |(script, _)| script);
    let hash = work_connect_domain::digest(script)
        .replace('-', "+")
        .replace('_', "/");
    HeaderValue::from_str(&format!("default-src 'none'; script-src 'sha256-{hash}='; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'"))
        .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"))
});

type Endpoint = State<Arc<Endpoints>>;

async fn discovery(State(state): Endpoint) -> Response {
    let issuer = &state.publication.issuer;
    Json(json!({
        "issuer": issuer, "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"), "jwks_uri": format!("{issuer}/jwks"),
        "scopes_supported": ["openid"], "response_types_supported": ["code"],
        "subject_types_supported": ["pairwise"], "id_token_signing_alg_values_supported": ["RS256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic"],
        "grant_types_supported": ["authorization_code"], "code_challenge_methods_supported": ["S256"]
    })).into_response()
}

async fn jwks(State(state): Endpoint) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        state.publication.jwks.clone(),
    )
        .into_response()
}

async fn authorize(
    State(state): Endpoint,
    query: Result<Query<Authorization>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Rejection> {
    let Query(request) = query.map_err(|_| Failure::Denied)?;
    let command = BeginAuthorizationCommand::new(state.slug.clone(), request);
    let start = state
        .commands
        .execute_once(command, CommandContext::new())
        .await?;
    let (page, same_site) = start.location.map_or_else(
        || (Html(state.form.clone()).into_response(), "Strict"),
        |location| (Redirect::to(&location).into_response(), "None"),
    );
    let cookie = format!(
        "{}={}; HttpOnly; Secure; Path=/; Max-Age=300; SameSite={same_site}",
        state.cookie, start.handle
    );
    Ok(([(header::SET_COOKIE, cookie)], page).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryForm {
    user: Option<String>,
    password: Option<String>,
    action: String,
}

async fn ldap(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<DirectoryForm>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(state.origin.as_str()) {
        return Err(Failure::Denied.into());
    }
    let Form(data) = form.map_err(|_| Failure::Denied)?;
    let proof = match data.action.as_str() {
        "cancel" => None,
        "login" => Some(Evidence::Directory(
            data.user.ok_or(Failure::Denied)?,
            data.password.ok_or(Failure::Denied)?,
        )),
        _ => return Err(Failure::Denied.into()),
    };
    finish(&state, &headers, proof).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostBinding {
    #[serde(rename = "SAMLResponse")]
    response: String,
}

async fn acs(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<PostBinding>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    let Form(data) = form.map_err(|_| Failure::Denied)?;
    finish(&state, &headers, Some(Evidence::Assertion(data.response))).await
}

async fn finish(
    state: &Endpoints,
    headers: &HeaderMap,
    proof: Option<Evidence>,
) -> Result<Response, Rejection> {
    let mut handles = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|item| item.trim().split_once('='))
        .filter_map(|(name, value)| (name == state.cookie).then_some(value));
    let handle = handles.next().ok_or(Failure::Denied)?;
    if handles.next().is_some() {
        return Err(Failure::Denied.into());
    }
    let command = CompleteAuthenticationCommand::new(state.slug.clone(), handle.to_owned(), proof);
    let target = state
        .commands
        .execute_once(command, CommandContext::new())
        .await?;
    let clear = format!(
        "{}=; HttpOnly; Secure; Path=/; Max-Age=0; SameSite=None",
        state.cookie
    );
    Ok(([(header::SET_COOKIE, clear)], Redirect::to(target.as_str())).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

async fn token(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<Exchange>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    let Form(data) = form.map_err(|_| Failure::Denied)?;
    if data.grant_type != "authorization_code" {
        return Err(Failure::Denied.into());
    }
    let encoded = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .ok_or(Failure::Denied)?;
    let credentials = String::from_utf8(STANDARD.decode(encoded).map_err(|_| Failure::Denied)?)
        .map_err(|_| Failure::Denied)?;
    let (client, secret) = credentials.split_once(':').ok_or(Failure::Denied)?;
    let command = RedeemAuthorizationCodeCommand::new(
        state.slug.clone(),
        client.to_owned(),
        secret.to_owned(),
        data.redirect_uri,
        data.code,
        data.code_verifier,
    );
    let tokens = state
        .commands
        .execute_once(command, CommandContext::new())
        .await?;
    Ok(Json(
        json!({"access_token": tokens.access_token, "token_type": "Bearer", "expires_in": 60,
        "id_token": tokens.id_token, "scope":"openid"}),
    )
    .into_response())
}

struct Rejection(Failure);

impl From<CommandError> for Rejection {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::Validation { .. } => Self(Failure::Denied),
            _ => Self(Failure::Unavailable),
        }
    }
}

impl From<Failure> for Rejection {
    fn from(error: Failure) -> Self {
        Self(error)
    }
}

impl IntoResponse for Rejection {
    fn into_response(self) -> Response {
        let (status, error) = match self.0 {
            Failure::Denied => (StatusCode::BAD_REQUEST, "invalid_request"),
            Failure::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable"),
        };
        (status, Json(json!({ "error": error }))).into_response()
    }
}
