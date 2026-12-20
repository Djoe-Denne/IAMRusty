//! HTTP delivery for the `WorkConnect` service.

pub mod directory;
pub mod scim;

use axum::{
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Extension, Form, Json, Router,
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
use work_connect_application::{BeginOutcome, WorkConnectMetrics};
use work_connect_domain::{digest, is_digest, port::Evidence, Authorization, Failure};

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
pub fn create_router(
    state: AppState,
    entries: Vec<(String, Publication)>,
    origin: &str,
    metrics: Arc<WorkConnectMetrics>,
) -> Router {
    let commands = state.command_service.clone();
    let mut builder = RouteBuilder::new(state).health_check().route(
        "/metrics",
        get(metrics_endpoint)
            .layer(Extension(metrics))
            .layer(middleware::from_fn(private_response)),
    );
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
        builder = builder.nest(&format!("/{slug}"), instance);
    }
    builder.into_router()
}

/// Attach service readiness and the same externally visible paths as the monolith.
pub fn create_prefixed_router(router: Router, probe: Arc<ReadinessProbe>) -> Router {
    Router::new().nest(SERVICE_PREFIX, attach_ready(router, probe))
}

async fn private_response(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    protect_response(&mut response);
    response
}

fn protect_response(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(
            "default-src 'none'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'",
        ));
}

static SCRIPT_HASH: LazyLock<String> = LazyLock::new(|| {
    let html = include_str!("directory.html");
    let script = html
        .split_once("<script>")
        .and_then(|(_, s)| s.split_once("</script>"))
        .map_or("", |(script, _)| script);
    work_connect_domain::digest(script)
        .replace('-', "+")
        .replace('_', "/")
});

type Endpoint = State<Arc<Endpoints>>;

/// Aggregate command counters only: no connection, request or identity data.
async fn metrics_endpoint(Extension(metrics): Extension<Arc<WorkConnectMetrics>>) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        metrics.render(),
    )
        .into_response()
}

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
    let outcome = state
        .commands
        .execute_once(command, CommandContext::new())
        .await?;
    let start = match outcome {
        BeginOutcome::Started(start) => start,
        BeginOutcome::Redirect(url) => return Ok(Redirect::to(url.as_str()).into_response()),
    };
    let attempt = digest(&start.handle);
    let name = format!("{}.{attempt}", state.cookie);
    let (page, same_site) = match start.location {
        None => {
            // Only a one-way selector goes in the page. The random handle stays HttpOnly.
            let html = state.form.replace("{{attempt}}", &attempt);
            (directory_form(html, &start.callback)?, "Strict")
        }
        Some(location) => (Redirect::to(&location).into_response(), "None"),
    };
    let cookie = format!(
        "{name}={}; HttpOnly; Secure; Path=/; Max-Age=300; SameSite={same_site}",
        start.handle
    );
    Ok(([(header::SET_COOKIE, cookie)], page).into_response())
}

fn directory_form(html: String, callback: &str) -> Result<Response, Rejection> {
    // Chromium checks form-action again on the 303 GET. Only the callback
    // accepted by Begin may accompany 'self', never a second CSP source.
    if !callback.starts_with("https://")
        || callback
            .bytes()
            .any(|b| !b.is_ascii_graphic() || b";,*'\"?#".contains(&b))
    {
        return Err(Rejection::Unavailable);
    }
    let policy = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'sha256-{}='; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self' {callback}; base-uri 'none'",
        *SCRIPT_HASH,
    )).map_err(|_| Rejection::Unavailable)?;
    // Fetch nulls Origin on native POST under no-referrer. Never send the authorize query.
    Ok((
        [
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("strict-origin"),
            ),
            (header::CONTENT_SECURITY_POLICY, policy),
        ],
        Html(html),
    )
        .into_response())
}

fn same_origin(headers: &HeaderMap, expected: &str) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    origins.next().and_then(|v| v.to_str().ok()) == Some(expected) && origins.next().is_none()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryForm {
    attempt: String,
    user: Option<String>,
    password: Option<String>,
    action: String,
}

async fn ldap(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<DirectoryForm>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    if !same_origin(&headers, &state.origin) {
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
    finish(&state, &headers, &data.attempt, proof).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostBinding {
    #[serde(rename = "SAMLResponse")]
    response: String,
    #[serde(rename = "RelayState")]
    relay_state: String,
}

async fn acs(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<PostBinding>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    let Form(data) = form.map_err(|_| Failure::Denied)?;
    if !is_digest(&data.relay_state) {
        return Err(Failure::Denied.into());
    }
    let proof = Evidence::Assertion {
        response: data.response,
        relay_state: data.relay_state.clone(),
    };
    finish(&state, &headers, &data.relay_state, Some(proof)).await
}

async fn finish(
    state: &Endpoints,
    headers: &HeaderMap,
    attempt: &str,
    proof: Option<Evidence>,
) -> Result<Response, Rejection> {
    if !is_digest(attempt) {
        return Err(Failure::Denied.into());
    }
    let cookie = format!("{}.{attempt}", state.cookie);
    let same_site = if matches!(&proof, Some(Evidence::Assertion { .. })) {
        "None"
    } else {
        "Strict"
    };
    let mut handles = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|item| item.trim().split_once('='))
        .filter_map(|(name, value)| (name == cookie).then_some(value));
    let handle = handles.next().ok_or(Failure::Denied)?;
    // Reject a relabelled cookie before the command consumes its transaction.
    if handles.next().is_some() || digest(handle) != attempt {
        return Err(Failure::Denied.into());
    }
    let command = CompleteAuthenticationCommand::new(state.slug.clone(), handle.to_owned(), proof);
    let target = state
        .commands
        .execute_once(command, CommandContext::new())
        .await?;
    let clear = format!("{cookie}=; HttpOnly; Secure; Path=/; Max-Age=0; SameSite={same_site}");
    Ok(([(header::SET_COOKIE, clear)], Redirect::to(target.as_str())).into_response())
}

// Ignore extension parameters, but reject competing client credentials (RFC 6749 §3.2, §5.2).
#[derive(Default, Deserialize)]
#[serde(default)]
struct Exchange {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
    client_id: Option<String>,
    client_secret: Option<String>,
    client_assertion: Option<String>,
}

impl Exchange {
    fn command(
        self,
        instance: String,
        headers: &HeaderMap,
    ) -> Result<RedeemAuthorizationCodeCommand, Rejection> {
        match self.grant_type.as_str() {
            "" => return Err(Rejection::InvalidRequest),
            "authorization_code" => {}
            _ => return Err(Rejection::UnsupportedGrantType),
        }
        if self.code.is_empty() || self.redirect_uri.is_empty() || self.code_verifier.is_empty() {
            return Err(Rejection::InvalidRequest);
        }
        let mut auth = headers.get_all(header::AUTHORIZATION).iter();
        let value = auth.next().ok_or(Rejection::InvalidClient)?;
        if auth.next().is_some() || self.client_secret.is_some() || self.client_assertion.is_some()
        {
            return Err(Rejection::InvalidRequest);
        }
        let encoded = value
            .to_str()
            .ok()
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Basic"))
            .map(|(_, encoded)| encoded.trim_start_matches(' '))
            .ok_or(Rejection::InvalidClient)?;
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| Rejection::InvalidClient)?;
        let credentials = std::str::from_utf8(&bytes).map_err(|_| Rejection::InvalidClient)?;
        let (client, secret) = credentials
            .split_once(':')
            .ok_or(Rejection::InvalidClient)?;
        if self.client_id.is_some_and(|id| id != client) {
            return Err(Rejection::InvalidRequest);
        }
        Ok(RedeemAuthorizationCodeCommand::new(
            instance,
            client.to_owned(),
            secret.to_owned(),
            self.redirect_uri,
            self.code,
            self.code_verifier,
        ))
    }
}

async fn token(
    State(state): Endpoint,
    headers: HeaderMap,
    form: Result<Form<Exchange>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Rejection> {
    let Form(data) = form.map_err(|_| Rejection::InvalidRequest)?;
    let command = data.command(state.slug.clone(), &headers)?;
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

enum Rejection {
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnsupportedGrantType,
    Unavailable,
}

impl From<CommandError> for Rejection {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::Validation { code, .. } if code == "invalid_client" => {
                Self::InvalidClient
            }
            CommandError::Validation { code, .. } if code == "invalid_grant" => Self::InvalidGrant,
            CommandError::Validation { .. } => Self::InvalidRequest,
            _ => Self::Unavailable,
        }
    }
}

impl From<Failure> for Rejection {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Denied => Self::InvalidRequest,
            Failure::InvalidClient => Self::InvalidClient,
            Failure::Unavailable => Self::Unavailable,
        }
    }
}

impl Rejection {
    const fn status_and_code(&self) -> (StatusCode, &'static str) {
        match self {
            Self::InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request"),
            Self::InvalidClient => (StatusCode::UNAUTHORIZED, "invalid_client"),
            Self::InvalidGrant => (StatusCode::BAD_REQUEST, "invalid_grant"),
            Self::UnsupportedGrantType => (StatusCode::BAD_REQUEST, "unsupported_grant_type"),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable"),
        }
    }
}

impl IntoResponse for Rejection {
    fn into_response(self) -> Response {
        let (status, error) = self.status_and_code();
        let mut response = (status, Json(json!({ "error": error }))).into_response();
        if matches!(self, Self::InvalidClient) {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"WorkConnect\""),
            );
        }
        response
    }
}

#[cfg(test)]
mod tests;
