//! Exact, same-origin browser adapter. No forwarded principal/host is trusted.

mod cookies;
mod guard;
pub(crate) mod provider;

use axum::{
    body::{to_bytes, Bytes},
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
    Extension, Json, Router,
};
use browser_session_proof::reference::ADMITTED_BROWSER_SESSION;
use iam_application::{
    command::{user::GetUserCommand, CommandContext},
    usecase::browser_session::{writer_budget, BrowserSessionUseCase},
};
use iam_domain::port::browser_session::{
    BrowserGrant, BrowserOperation, BrowserPasswordOutcome, BrowserSessionError,
};
use rustycog::http::{AppState, AuthPrincipal, PeerClientCertificate};
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::{sync::Arc, time::Duration};

use cookies::ReferenceKind;
pub use guard::BrowserHttpContext;

// A pre-termination checkpoint can still support three seconds of replica
// proof age plus at most one second of Check delivery. Begin after writer commit.
const LOGOUT_CONFIRMATION_HORIZON: Duration = Duration::from_secs(4);
const LOGOUT_RESPONSE_BUDGET: Duration = Duration::from_secs(8);

/// Apply only to a router bound exclusively by a TLS listener.
pub fn for_tls_listener(router: Router) -> Router {
    router.layer(Extension(guard::TlsListener))
}

pub(super) struct BrowserRejection(pub StatusCode, pub &'static str);

impl IntoResponse for BrowserRejection {
    fn into_response(self) -> Response {
        let message = if self.1 == "invalid_credentials" {
            "The email address or password is incorrect."
        } else {
            match self.1 {
                "csrf_rejected" => "The request origin was rejected.",
                "session_unavailable" => "The session is unavailable.",
                "flow_unavailable" => "The sign-in attempt is unavailable.",
                "too_many_attempts" => "Too many attempts. Please try again later.",
                "invalid_code" => "The authenticator code is invalid.",
                "provider_cancelled" => "Provider sign-in was cancelled.",
                "provider_authentication_failed" => "Provider sign-in did not complete.",
                "authentication_unavailable" => "Authentication is temporarily unavailable.",
                _ => "The browser request is invalid.",
            }
        };
        let mut response = (
            self.0,
            Json(json!({"error":{"code":self.1,"message":message}})),
        )
            .into_response();
        no_store(&mut response);
        if self.0 == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, "60".parse().expect("static header"));
        }
        response
    }
}

impl From<BrowserSessionError> for BrowserRejection {
    fn from(error: BrowserSessionError) -> Self {
        use BrowserSessionError as E;
        match error {
            E::InvalidRequest => Self(StatusCode::BAD_REQUEST, "invalid_request"),
            E::SessionUnavailable => Self(StatusCode::UNAUTHORIZED, "session_unavailable"),
            E::FlowUnavailable => Self(StatusCode::CONFLICT, "flow_unavailable"),
            E::InvalidCredentials => Self(StatusCode::UNAUTHORIZED, "invalid_credentials"),
            E::InvalidCode => Self(StatusCode::BAD_REQUEST, "invalid_code"),
            E::ProviderCancelled => Self(StatusCode::BAD_REQUEST, "provider_cancelled"),
            E::ProviderAuthenticationFailed => {
                Self(StatusCode::BAD_REQUEST, "provider_authentication_failed")
            }
            E::Throttled => Self(StatusCode::TOO_MANY_REQUESTS, "too_many_attempts"),
            E::Unavailable => Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication_unavailable",
            ),
        }
    }
}

fn unavailable() -> BrowserRejection {
    BrowserSessionError::Unavailable.into()
}

fn invalid_request() -> BrowserRejection {
    BrowserSessionError::InvalidRequest.into()
}

fn object_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, BrowserRejection> {
    if body.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid_request());
    }
    serde_json::from_slice(body).map_err(|_| invalid_request())
}

fn no_store(response: &mut Response) {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store".parse().expect("static header"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        "no-referrer".parse().expect("static header"),
    );
}

pub(crate) async fn response_policy(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let browser = path.starts_with("/api/browser/")
        || path.starts_with("/iam/api/browser/")
        || matches!(
            path,
            "/api/auth/github/callback" | "/iam/api/auth/github/callback"
        );
    let mut response = next.run(request).await;
    if browser {
        no_store(&mut response);
    }
    response
}

pub fn router(state: AppState, context: Option<Arc<BrowserHttpContext>>) -> Router {
    let mut router = Router::new()
        .route("/api/browser/challenge", any(dispatch))
        .route("/api/browser/password", any(password))
        .route("/api/browser/github/start", any(provider::start))
        .route("/api/browser/complete", any(dispatch))
        .route("/api/browser/mfa", any(dispatch))
        .route("/api/browser/renew", any(dispatch))
        .route("/api/browser/logout", any(dispatch));
    if !context
        .as_ref()
        .is_some_and(|browser| browser.replicated_account())
    {
        router = router.route("/api/browser/account", any(dispatch));
    }
    router
        .with_state(state)
        .layer(Extension(context.clone()))
        .layer(middleware::from_fn_with_state(context, boundary))
}

pub(crate) async fn replicated_account(
    State(state): State<AppState>,
    Extension(issuer): Extension<crate::PlatformIssuer>,
    auth: AuthPrincipal,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let headers = request.headers();
    if request.method() != axum::http::Method::GET
        || request.uri().query().is_some()
        || request
            .extensions()
            .get::<PeerClientCertificate>()
            .is_none()
        || guard::one_header(headers, ADMITTED_BROWSER_SESSION)? != Some("verified")
        || auth.principal.issuer != issuer.as_str()
    {
        return Err(BrowserSessionError::SessionUnavailable.into());
    }
    tokio::time::timeout(Duration::from_secs(1), to_bytes(request.into_body(), 0))
        .await
        .map_err(|_| invalid_request())?
        .map_err(|_| invalid_request())?;
    let user = read_account(&state, auth.principal.subject).await?;
    Ok(Json(user).into_response())
}

async fn boundary(
    State(context): State<Option<Arc<BrowserHttpContext>>>,
    request: Request,
    next: Next,
) -> Response {
    let response = async {
        let context = context.as_ref().ok_or_else(unavailable)?;
        context.check(&request)?;
        let _permit = context.slots.try_acquire().map_err(|_| unavailable())?;
        let response_budget =
            if context.replicated_account() && request.uri().path().ends_with("/logout") {
                LOGOUT_RESPONSE_BUDGET
            } else {
                Duration::from_secs(5)
            };
        tokio::time::timeout(response_budget, next.run(request))
            .await
            .map_err(|_| unavailable())
    }
    .await;
    let mut response = match response {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    no_store(&mut response);
    response
}

async fn dispatch(
    State(state): State<AppState>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let context = context.as_ref().ok_or_else(unavailable)?;
    let path = request.uri().path();
    let operation = path
        .rsplit('/')
        .next()
        .ok_or_else(invalid_request)?
        .to_owned();
    let method = request.method().as_str();
    let expected = if operation == "account" {
        "GET"
    } else {
        "POST"
    };
    if method != expected {
        return Err(BrowserRejection(
            StatusCode::METHOD_NOT_ALLOWED,
            "invalid_request",
        ));
    }
    let (headers, body) = browser_body(request).await?;
    match operation.as_str() {
        "challenge" => challenge(&context.service, &headers, &body).await,
        "complete" => provider::complete(&context.service, &state, &headers, &body).await,
        "account" if body.is_empty() => account(&context.service, &state, &headers).await,
        "mfa" => mfa(&context.service, &state, &headers, &body).await,
        "renew" | "logout" => lifecycle(context, &headers, &body, &operation).await,
        _ => Err(invalid_request()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeBody {
    operation: String,
    public_jwk: Option<Box<RawValue>>,
}

async fn challenge(
    service: &BrowserSessionUseCase,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, BrowserRejection> {
    let body: ChallengeBody = object_body(body)?;
    let operation = match body.operation.as_str() {
        "password" => BrowserOperation::Password,
        "account" => BrowserOperation::Account,
        "mfa" => BrowserOperation::Mfa,
        "renew" => BrowserOperation::Renew,
        "logout" => BrowserOperation::Logout,
        "github_start" => BrowserOperation::GithubStart,
        "complete" => BrowserOperation::Complete,
        _ => return Err(invalid_request()),
    };
    let reference = cookies::read(headers, reference_kind(operation))?;
    let challenge = writer_budget(service.store.challenge(
        operation,
        reference.as_deref(),
        body.public_jwk.as_ref().map(|value| value.get()),
    ))
    .await?;
    let mut response = Json(json!({
        "nonce": challenge.nonce, "key_id": challenge.key_id,
        "server_time": challenge.server_time, "expires_in": 60,
    }))
    .into_response();
    if let Some(reference) = challenge.flow_reference {
        cookies::set(&mut response, ReferenceKind::Pending, &reference, 600)?;
    }
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordBody {
    email: String,
    password: String,
    return_to: Option<String>,
}

async fn consume(
    service: &BrowserSessionUseCase,
    headers: &HeaderMap,
    operation: BrowserOperation,
) -> Result<BrowserGrant, BrowserRejection> {
    let (reference, proof) = request_proof(headers, operation)?;
    writer_budget(service.store.consume(operation, &reference, proof))
        .await
        .map_err(Into::into)
}

fn request_proof(
    headers: &HeaderMap,
    operation: BrowserOperation,
) -> Result<(String, &str), BrowserRejection> {
    let reference = cookies::read(headers, reference_kind(operation))?
        .ok_or_else(|| BrowserRejection::from(BrowserSessionError::SessionUnavailable))?;
    let proof = guard::one_header(headers, "dpop")?
        .ok_or_else(|| BrowserRejection::from(BrowserSessionError::SessionUnavailable))?;
    Ok((reference, proof))
}

fn reference_kind(operation: BrowserOperation) -> ReferenceKind {
    if operation.uses_pending_reference() {
        ReferenceKind::Pending
    } else {
        ReferenceKind::Session
    }
}

async fn read_account(
    state: &AppState,
    user_id: uuid::Uuid,
) -> Result<crate::handlers::user::UserResponse, BrowserRejection> {
    let context = CommandContext::new()
        .with_user_id(user_id)
        .with_metadata("operation".into(), "get_user".into());
    let user = state
        .command_service
        .execute(GetUserCommand::new(user_id), context)
        .await
        .map_err(|_| unavailable())?;
    Ok(user.into())
}

async fn password(
    State(state): State<AppState>,
    Extension(context): Extension<Option<Arc<BrowserHttpContext>>>,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let context = context.as_ref().ok_or_else(unavailable)?;
    let source = context.source(&request)?;
    let (headers, bytes) = browser_body(request).await?;
    let body: PasswordBody = object_body(&bytes)?;
    let service = &context.service;
    let grant = consume(service, &headers, BrowserOperation::Password).await?;
    let _permit = context
        .limiter
        .admit_browser_password(source, &body.email)
        .map_err(|_| BrowserRejection::from(BrowserSessionError::Throttled))?;
    let outcome = service
        .password(
            &grant,
            &body.email,
            &body.password,
            body.return_to.as_deref(),
        )
        .await?;
    finalized(service, &state, outcome).await
}

async fn browser_body(request: Request) -> Result<(HeaderMap, Bytes), BrowserRejection> {
    let (parts, body) = request.into_parts();
    // Both references are parsed even if only one kind is selected.
    cookies::validate(&parts.headers)?;
    let bytes = to_bytes(body, 16 * 1024)
        .await
        .map_err(|_| invalid_request())?;
    Ok((parts.headers, bytes))
}

async fn finalized(
    service: &BrowserSessionUseCase,
    state: &AppState,
    outcome: BrowserPasswordOutcome,
) -> Result<Response, BrowserRejection> {
    match outcome {
        BrowserPasswordOutcome::PendingFactor => Ok((
            StatusCode::ACCEPTED,
            Json(json!({"state":"mfa_required","method":"totp"})),
        )
            .into_response()),
        BrowserPasswordOutcome::Authenticated {
            reference,
            user_id,
            return_to,
            admission,
            expires_at,
            password_login_email,
        } => {
            let user = read_account(state, user_id).await?;
            writer_budget(service.store.admit_account(&admission)).await?;
            let mut response = Json(json!({
                "state":"authenticated", "user":user, "return_to":return_to,
            }))
            .into_response();
            let remaining = u32::try_from((expires_at - chrono::Utc::now()).num_seconds())
                .map_err(|_| unavailable())?;
            if remaining == 0 {
                return Err(unavailable());
            }
            cookies::set(&mut response, ReferenceKind::Session, &reference, remaining)?;
            cookies::set(&mut response, ReferenceKind::Pending, "", 0)?;
            if let Some(email) = password_login_email {
                service.record_password_login(user_id, email).await;
            }
            Ok(response)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MfaBody {
    code: String,
}

async fn mfa(
    service: &BrowserSessionUseCase,
    state: &AppState,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, BrowserRejection> {
    let body: MfaBody = object_body(body)?;
    let grant = consume(service, headers, BrowserOperation::Mfa).await?;
    let outcome = service.mfa(&grant, &body.code).await?;
    finalized(service, state, outcome).await
}

struct EmptyBody {}

impl<'de> Deserialize<'de> for EmptyBody {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        if !fields.is_empty() {
            return Err(serde::de::Error::custom(
                "expected an empty browser request object",
            ));
        }
        Ok(Self {})
    }
}

async fn lifecycle(
    context: &BrowserHttpContext,
    headers: &HeaderMap,
    body: &Bytes,
    operation: &str,
) -> Result<Response, BrowserRejection> {
    let _: EmptyBody = object_body(body)?;
    let operation = match operation {
        "renew" => BrowserOperation::Renew,
        "logout" => BrowserOperation::Logout,
        _ => return Err(invalid_request()),
    };
    if context.replicated_account() {
        if headers.contains_key(header::AUTHORIZATION) {
            return Err(invalid_request());
        }
        let (reference, proof) = request_proof(headers, operation)?;
        await_established_confirmation(
            operation,
            context
                .service
                .store
                .established_lifecycle(operation, &reference, proof),
        )
        .await?;
    } else {
        let grant = consume(&context.service, headers, operation).await?;
        if operation == BrowserOperation::Logout {
            writer_budget(context.service.store.logout(&grant)).await?;
        } else {
            writer_budget(context.service.store.renew(&grant)).await?;
        }
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if operation == BrowserOperation::Logout {
        cookies::set(&mut response, ReferenceKind::Session, "", 0)?;
    }
    Ok(response)
}

async fn await_established_confirmation(
    operation: BrowserOperation,
    work: impl std::future::Future<Output = Result<(), BrowserSessionError>>,
) -> Result<(), BrowserRejection> {
    writer_budget(work).await?;
    if operation == BrowserOperation::Logout {
        tokio::time::sleep(LOGOUT_CONFIRMATION_HORIZON).await;
    }
    Ok(())
}

async fn account(
    service: &BrowserSessionUseCase,
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Response, BrowserRejection> {
    let grant = consume(service, headers, BrowserOperation::Account).await?;
    let id = grant
        .user_id
        .ok_or_else(|| BrowserRejection::from(BrowserSessionError::SessionUnavailable))?;
    let user = read_account(state, id).await?;
    writer_budget(service.store.admit_account(&grant)).await?;
    Ok(Json(user).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn logout_confirmation_horizon_starts_only_after_the_writer_replies() {
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let (commit, committed) = tokio::sync::oneshot::channel();
        let reply = tokio::spawn(await_established_confirmation(
            BrowserOperation::Logout,
            async move {
                entered.send(()).expect("signal writer entry");
                committed.await.expect("confirm writer commit");
                Ok(())
            },
        ));
        waiting.await.expect("writer started");
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(!reply.is_finished());
        let commit_time = tokio::time::Instant::now();
        commit.send(()).expect("writer completed");
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(3999)).await;
        assert!(!reply.is_finished());
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(reply.await.expect("join browser response").is_ok());
        assert_eq!(commit_time.elapsed(), Duration::from_secs(4));
    }

    #[test]
    fn browser_session_errors_are_uniform_and_never_cacheable() {
        for error in [
            BrowserSessionError::InvalidRequest,
            BrowserSessionError::SessionUnavailable,
            BrowserSessionError::FlowUnavailable,
            BrowserSessionError::InvalidCredentials,
            BrowserSessionError::InvalidCode,
            BrowserSessionError::Throttled,
            BrowserSessionError::Unavailable,
        ] {
            let response = BrowserRejection::from(error).into_response();
            assert_eq!(
                response.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store"
            );
            assert_eq!(
                response.headers().get(header::REFERRER_POLICY).unwrap(),
                "no-referrer"
            );
            assert!(response.headers().get(header::SET_COOKIE).is_none());
            assert!(response.status().is_client_error() || response.status().is_server_error());
        }
    }

    #[tokio::test]
    async fn browser_session_invalid_credentials_keeps_the_fixed_safe_envelope() {
        let response =
            BrowserRejection::from(BrowserSessionError::InvalidCredentials).into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            json!({"error": {
                "code": "invalid_credentials",
                "message": "The email address or password is incorrect."
            }})
        );
    }

    #[test]
    fn browser_session_factor_and_lifecycle_bodies_never_accept_identity_or_navigation() {
        assert!(object_body::<MfaBody>(br#"["123456"]"#).is_err());
        assert!(object_body::<PasswordBody>(br#"["email","password",null]"#).is_err());
        assert!(object_body::<ChallengeBody>(br#"["password",null]"#).is_err());
        assert!(serde_json::from_str::<MfaBody>(r#"{"code":"123456"}"#).is_ok());
        assert!(
            serde_json::from_str::<MfaBody>(r#"{"code":"123456","return_to":"/status"}"#).is_err()
        );
        assert!(
            serde_json::from_str::<MfaBody>(r#"{"code":"123456","user_id":"client"}"#).is_err()
        );
        assert!(serde_json::from_str::<MfaBody>(r#"{}"#).is_err());
        assert!(serde_json::from_str::<EmptyBody>(r#"{}"#).is_ok());
        for body in [
            r#"{"user_id":"client"}"#,
            r#"{"return_to":"/status"}"#,
            "null",
            "[]",
        ] {
            assert!(serde_json::from_str::<EmptyBody>(body).is_err());
        }
    }
}
