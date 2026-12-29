//! Exact, same-origin browser adapter. No forwarded principal/host is trusted.

#[cfg(test)]
pub(crate) mod account_tests;
mod authenticator;
mod cookies;
pub(crate) mod enterprise_signup;
pub(crate) mod github_signup;
mod guard;
pub(crate) mod link;
pub(crate) mod provider;
mod signup;
pub(crate) mod work_test;

use axum::{
    body::{to_bytes, Bytes},
    extract::{Request, State},
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
    Extension, Json, Router,
};
use browser_session_proof::reference::ADMITTED_BROWSER_SESSION;
use iam_application::usecase::{
    browser_session::{BrowserCompletion, BrowserPasswordRequest, BrowserSessionUseCase},
    user::UserProfile,
};
use iam_domain::port::browser_session::{
    BrowserChallenge, BrowserLoginBootstrap, BrowserOperation, BrowserSessionError,
};
use rustycog::http::{AppState, AuthPrincipal, PeerClientCertificate, PeerWorkloadIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{json, value::RawValue};
use std::{sync::Arc, time::Duration};

use cookies::ReferenceKind;
pub use guard::BrowserHttpContext;

const LOGOUT_RESPONSE_BUDGET: Duration = Duration::from_secs(8);

/// Apply only to a router bound exclusively by a TLS listener.
pub fn for_tls_listener(router: Router) -> Router {
    router.layer(Extension(guard::TlsListener))
}

#[derive(Debug)]
pub(super) struct BrowserRejection(pub StatusCode, pub &'static str);

impl IntoResponse for BrowserRejection {
    fn into_response(self) -> Response {
        if self.0 == StatusCode::FORBIDDEN
            && browser_session_proof::step_up::HighBlastRadiusAction::ALL
                .iter()
                .any(|action| action.as_str() == self.1)
        {
            let mut response = (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error_code": browser_session_proof::step_up::STEP_UP_REQUIRED_CODE,
                    "action": self.1,
                    "max_age_secs": browser_session_proof::step_up::STEP_UP_MAX_AGE_SECS,
                })),
            )
                .into_response();
            no_store(&mut response);
            return response;
        }
        let message = if self.1 == "invalid_credentials" {
            "The email address or password is incorrect."
        } else {
            match self.1 {
                "csrf_rejected" => "The request origin was rejected.",
                "session_unavailable" => "The session is unavailable.",
                "flow_unavailable" => "The sign-in attempt is unavailable.",
                "registration_incomplete" => "Complete registration before signing in.",
                "username_taken" => "That username is already taken. Choose another username.",
                "email_not_verified" => "Confirm your email address before signing in.",
                "existing_account" => "Use your existing account to continue.",
                "provider_sign_in_required" => "Use provider sign-in to continue.",
                "too_many_attempts" => "Too many attempts. Please try again later.",
                "invalid_code" => "The authenticator code is invalid.",
                "provider_cancelled" => "Provider sign-in was cancelled.",
                "provider_authentication_failed" => "Provider sign-in did not complete.",
                "authentication_unavailable" => "Authentication is temporarily unavailable.",
                "reauthentication_required" => "Sign in again before linking GitHub.",
                "verified_address_required" => {
                    "Verify an existing account email address before linking GitHub."
                }
                "provider_already_linked" => "This GitHub method cannot be linked.",
                "provider_email_conflict" => "The provider email address cannot be added.",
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
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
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
            E::RegistrationIncomplete => Self(StatusCode::CONFLICT, "registration_incomplete"),
            E::UsernameTaken => Self(StatusCode::CONFLICT, "username_taken"),
            E::EmailNotVerified => Self(StatusCode::CONFLICT, "email_not_verified"),
            E::ExistingAccount => Self(StatusCode::CONFLICT, "existing_account"),
            E::ProviderSignInRequired => Self(StatusCode::CONFLICT, "provider_sign_in_required"),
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
            E::StepUpRequired(action) => Self(StatusCode::FORBIDDEN, action),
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
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
}

pub(crate) async fn response_policy(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let normalized = path.strip_prefix("/iam").unwrap_or(path);
    let sensitive_auth = normalized.starts_with("/api/browser/")
        || normalized == "/api/auth/verify"
        || normalized.starts_with("/api/auth/password/")
        || normalized
            .strip_prefix("/api/auth/")
            .and_then(|route| route.split_once('/'))
            .is_some_and(|(_, action)| {
                matches!(action, "callback" | "signup-callback" | "test-callback")
            });
    let mut response = next.run(request).await;
    if sensitive_auth {
        no_store(&mut response);
    }
    response
}

fn attach_account_lifecycle_browser_routes(router: Router<AppState>) -> Router<AppState> {
    router
        .route(
            "/api/browser/account-lifecycle/challenge-code",
            any(crate::handlers::account_lifecycle::browser_challenge_code),
        )
        .route(
            "/api/browser/account-lifecycle/reactivate",
            any(crate::handlers::account_lifecycle::browser_reactivate),
        )
        .route(
            "/api/browser/account-lifecycle/follow-up/authenticate",
            any(crate::handlers::account_lifecycle::browser_followup_authenticate),
        )
        .route(
            "/api/browser/account-lifecycle/follow-up/status",
            any(crate::handlers::account_lifecycle::browser_followup_status),
        )
        .route(
            "/api/browser/account-lifecycle/follow-up/cancel-deletion",
            any(crate::handlers::account_lifecycle::browser_followup_cancel_deletion),
        )
        .route(
            "/api/browser/account-lifecycle/follow-up/cancel-transfer",
            any(crate::handlers::account_lifecycle::browser_followup_cancel_transfer),
        )
        .route(
            "/api/browser/account-lifecycle/follow-up/close",
            any(crate::handlers::account_lifecycle::browser_followup_close),
        )
}

pub fn router(state: AppState, context: Option<Arc<BrowserHttpContext>>) -> Router {
    let mut router = attach_account_lifecycle_browser_routes(
        Router::new()
            .route("/api/browser/challenge", any(dispatch))
            .route("/api/browser/password", any(password))
            .route("/api/browser/signup", any(signup::start))
            .route("/api/browser/signup/complete", any(signup::complete))
            .route("/api/browser/github/start", any(provider::start))
            .route(
                "/api/browser/github/signup/start",
                any(github_signup::start),
            )
            .route(
                "/api/browser/github/signup/complete",
                any(github_signup::complete),
            )
            .route(
                "/api/browser/github/signup/confirm",
                any(github_signup::confirm),
            )
            .route("/api/browser/complete", any(dispatch))
            .route("/api/browser/github/link/start", any(link::start))
            .route("/api/browser/github/link/complete", any(link::complete))
            .route("/api/browser/github/link/confirm", any(link::confirm))
            .route("/api/browser/mfa", any(dispatch))
            .route("/api/browser/authenticator", any(dispatch))
            .route("/api/browser/renew", any(dispatch))
            .route("/api/browser/logout", any(dispatch))
            .route("/api/browser/step-up", any(dispatch)),
    );
    if !context
        .as_ref()
        .is_some_and(|browser| browser.replicated_account())
    {
        router = router.route("/api/browser/account", any(dispatch));
    }
    if context
        .as_ref()
        .is_some_and(|browser| browser.enterprise_sign_in())
    {
        router = router
            .route(
                "/api/browser/enterprise/connections",
                any(provider::discover_enterprise),
            )
            .route(
                "/api/browser/enterprise/start",
                any(provider::start_enterprise),
            )
            .route(
                "/api/browser/enterprise/signup/start",
                any(enterprise_signup::start),
            )
            .route(
                "/api/browser/enterprise/signup/complete",
                any(enterprise_signup::complete),
            )
            .route(
                "/api/browser/enterprise/signup/confirm",
                any(enterprise_signup::confirm),
            )
            .route(
                "/api/browser/enterprise/signup/cancel",
                any(enterprise_signup::cancel),
            )
            .route("/api/browser/enterprise/link/start", any(link::start_work))
            .route(
                "/api/browser/enterprise/link/cancel",
                any(link::cancel_work),
            )
            .route("/api/browser/enterprise/test/start", any(work_test::start))
            .route(
                "/api/browser/enterprise/link/complete",
                any(link::finish_work),
            )
            .route(
                "/api/browser/enterprise/link/confirm",
                any(link::finish_work),
            );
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
        || (request
            .extensions()
            .get::<Arc<PeerWorkloadIdentity>>()
            .is_none()
            && request
                .extensions()
                .get::<PeerClientCertificate>()
                .is_none())
        || guard::one_header(headers, ADMITTED_BROWSER_SESSION)? != Some("verified")
        || auth.principal.issuer != issuer.as_str()
    {
        return Err(BrowserSessionError::SessionUnavailable.into());
    }
    tokio::time::timeout(Duration::from_secs(1), to_bytes(request.into_body(), 0))
        .await
        .map_err(|_| invalid_request())?
        .map_err(|_| invalid_request())?;
    let user =
        BrowserSessionUseCase::read_account(&state.command_service, auth.principal.subject).await?;
    Ok(account_response(user))
}

async fn enforce_mutating_dpop_payload_hash(request: Request) -> Result<Request, BrowserRejection> {
    if !browser_session_proof::is_mutating_method(request.method().as_str()) {
        return Ok(request);
    }
    let Some(dpop) = guard::one_header(request.headers(), "dpop")?.map(str::to_owned) else {
        return Ok(request);
    };
    let (parts, body) = request.into_parts();
    let bytes = tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 16 * 1024))
        .await
        .map_err(|_| invalid_request())?
        .map_err(|_| invalid_request())?;
    browser_session_proof::verify_mutating_payload_hash_claim(&dpop, parts.method.as_str(), &bytes)
        .map_err(|_| BrowserSessionError::SessionUnavailable)?;
    Ok(Request::from_parts(parts, axum::body::Body::from(bytes)))
}

async fn boundary(
    State(context): State<Option<Arc<BrowserHttpContext>>>,
    request: Request,
    next: Next,
) -> Response {
    let response = async {
        let context = context.as_ref().ok_or_else(unavailable)?;
        let is_lifecycle = request.uri().path().contains("/account-lifecycle/");
        if is_lifecycle {
            context.check_lifecycle(&request)?;
        } else {
            context.check(&request)?;
        }
        let _permit = context.slots.try_acquire().map_err(|_| unavailable())?;
        if is_lifecycle || request.uri().path().ends_with("/enterprise/connections") {
            let peer = context.source(&request)?;
            context.charge(peer).await?;
        }
        let request = enforce_mutating_dpop_payload_hash(request).await?;
        let response_budget = match (
            context.replicated_account(),
            request.uri().path().rsplit('/').next(),
        ) {
            (true, Some("logout")) => LOGOUT_RESPONSE_BUDGET,
            (true, Some("authenticator" | "mfa")) => Duration::from_secs(9),
            _ => Duration::from_secs(5),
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
    if operation == "challenge" {
        return challenge(context, request).await;
    }
    let source = context.source(&request);
    let (headers, body) = browser_body(request).await?;
    match operation.as_str() {
        "complete" => provider::complete(&context.service, &state, &headers, &body).await,
        "account" if body.is_empty() => account(&context.service, &state, &headers).await,
        "mfa" => mfa(context, &state, &headers, &body).await,
        "authenticator" => {
            authenticator::change(context, &headers, &body, BrowserOperation::Authenticator).await
        }
        "step-up" => step_up(context, source, &headers, &body).await,
        "renew" | "logout" => lifecycle(context, &headers, &body, &operation).await,
        _ => Err(invalid_request()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeBody {
    operation: String,
    public_jwk: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "guided_flag")]
    guided_existing: Option<bool>,
}

fn guided_flag<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(input).map(Some)
}

async fn admitted_challenge(
    context: &BrowserHttpContext,
    parts: &Parts,
    name: &str,
) -> Result<(BrowserOperation, Option<String>), BrowserRejection> {
    let headers = &parts.headers;
    let operation = match name {
        "password" => BrowserOperation::Password,
        "account" => BrowserOperation::Account,
        "mfa" => BrowserOperation::Mfa,
        "authenticator" => BrowserOperation::Authenticator,
        "renew" => BrowserOperation::Renew,
        "logout" => BrowserOperation::Logout,
        "step_up" => BrowserOperation::StepUp,
        "github_start" => BrowserOperation::GithubStart,
        "enterprise_start" if context.enterprise_sign_in() => BrowserOperation::EnterpriseStart,
        "complete" => BrowserOperation::Complete,
        "signup" => BrowserOperation::Signup,
        "signup_complete" => BrowserOperation::SignupComplete,
        "github_signup_start" => BrowserOperation::GithubSignupStart,
        "github_signup_complete" => BrowserOperation::GithubSignupComplete,
        "github_signup_confirm" => BrowserOperation::GithubSignupConfirm,
        name if context.enterprise_sign_in() => {
            // Enterprise signup may consult the writer to rule out an active session.
            context.charge_pending(&parts.extensions, headers).await?;
            let operation = enterprise_signup::operation(name, headers, &context.service).await?;
            return Ok((operation, operation_reference(headers, operation)?));
        }
        _ => return Err(invalid_request()),
    };
    if context.replicated_account() && !operation.uses_pending_reference() {
        // The established route belongs exclusively to the Check worker.
        return Err(invalid_request());
    }
    let reference = operation_reference(headers, operation)?;
    if let Some(digest) = guard::challenge_reference(operation, reference.as_deref())? {
        context
            .limiter
            .admit_session_challenge(&digest)
            .await
            .map_err(guard::admission_error)?;
    } else {
        context.charge_pending(&parts.extensions, headers).await?;
    }
    Ok((operation, reference))
}

async fn challenge(
    context: &BrowserHttpContext,
    request: Request,
) -> Result<Response, BrowserRejection> {
    let service = &context.service;
    let (parts, bytes) = browser_parts(request).await?;
    let headers = &parts.headers;
    let body: ChallengeBody = object_body(&bytes)?;
    let (operation, reference) = admitted_challenge(context, &parts, &body.operation).await?;
    let public_jwk = body.public_jwk.as_ref().map(|value| value.get());
    let shared = context.enterprise_sign_in()
        && matches!(
            operation,
            BrowserOperation::EnterpriseStart
                | BrowserOperation::Password
                | BrowserOperation::GithubStart
        );
    let generation = shared
        .then(|| cookies::read(headers, ReferenceKind::Generation))
        .transpose()?
        .flatten();
    let challenge = if shared {
        if operation == BrowserOperation::EnterpriseStart {
            cookies::reserve_attempt(headers)?;
        }
        let session = cookies::read(headers, ReferenceKind::Session)?;
        service
            .challenge_login(BrowserLoginBootstrap {
                operation,
                public_jwk: public_jwk.ok_or_else(invalid_request)?,
                generation: generation.as_deref(),
                pending: reference.as_deref(),
                session: session.as_deref(),
                guided_existing: body.guided_existing.unwrap_or(false),
            })
            .await?
    } else if matches!(
        operation,
        BrowserOperation::Password | BrowserOperation::GithubStart
    ) {
        let session = cookies::read(headers, ReferenceKind::Session)?;
        service
            .challenge_for_auth(
                operation,
                reference.as_deref(),
                public_jwk,
                body.guided_existing.unwrap_or(false),
                session.as_deref(),
            )
            .await?
    } else {
        if body.guided_existing.is_some() {
            return Err(invalid_request());
        }
        service
            .challenge(operation, reference.as_deref(), public_jwk)
            .await?
    };
    challenge_response(operation, challenge, generation.as_deref())
}

fn challenge_response(
    operation: BrowserOperation,
    challenge: BrowserChallenge,
    generation: Option<&str>,
) -> Result<Response, BrowserRejection> {
    let mut response = Json(json!({
        "nonce": challenge.nonce, "key_id": challenge.key_id,
        "server_time": challenge.server_time, "expires_in": 60,
    }))
    .into_response();
    if operation == BrowserOperation::EnterpriseStart {
        let generation = challenge
            .new_generation
            .as_deref()
            .or(generation)
            .ok_or_else(unavailable)?;
        let reference = challenge.flow_reference.ok_or_else(unavailable)?;
        cookies::set_attempt(
            &mut response,
            generation,
            &challenge.key_id,
            &reference,
            600,
        )?;
    } else if let Some(reference) = challenge.flow_reference {
        cookies::set(&mut response, ReferenceKind::Pending, &reference, 600)?;
    }
    if let Some(generation) = challenge.new_generation {
        cookies::set(&mut response, ReferenceKind::Generation, &generation, 600)?;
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

fn request_proof(
    headers: &HeaderMap,
    operation: BrowserOperation,
) -> Result<(String, &str), BrowserRejection> {
    if matches!(
        operation,
        BrowserOperation::Password | BrowserOperation::GithubStart
    ) && headers.contains_key("x-oodhive-login-key")
    {
        return Err(invalid_request());
    }
    let reference = if operation == BrowserOperation::EnterpriseStart {
        cookies::attempt(headers)?
    } else {
        operation_reference(headers, operation)?
    }
    .ok_or_else(|| BrowserRejection::from(BrowserSessionError::SessionUnavailable))?;
    let proof = guard::one_header(headers, "dpop")?
        .ok_or_else(|| BrowserRejection::from(BrowserSessionError::SessionUnavailable))?;
    Ok((reference, proof))
}

fn operation_reference(
    headers: &HeaderMap,
    operation: BrowserOperation,
) -> Result<Option<String>, BrowserRejection> {
    if matches!(
        operation,
        BrowserOperation::Complete | BrowserOperation::Mfa
    ) {
        if let Some(reference) = cookies::attempt(headers)? {
            return Ok(Some(reference));
        }
    }
    cookies::read(headers, reference_kind(operation))
}

const fn reference_kind(operation: BrowserOperation) -> ReferenceKind {
    if operation.uses_pending_reference() {
        ReferenceKind::Pending
    } else {
        ReferenceKind::Session
    }
}

#[derive(Serialize)]
struct BrowserAccountResponse {
    #[serde(flatten)]
    user: crate::handlers::user::UserResponse,
    github_linked: bool,
}

fn account_response(profile: UserProfile) -> Response {
    Json(BrowserAccountResponse {
        github_linked: profile.github_linked,
        user: profile.into(),
    })
    .into_response()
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
    let (reference, proof) = request_proof(&headers, BrowserOperation::Password)?;
    let outcome = service
        .password(
            &state.command_service,
            &BrowserPasswordRequest {
                reference: &reference,
                proof,
                email: &body.email,
                password: &body.password,
                return_to: body.return_to.as_deref(),
            },
            || async {
                context
                    .limiter
                    .admit_browser_password(source, &body.email)
                    .await
                    .map_err(guard::admission_error)
            },
        )
        .await?;
    finalize_attempt(outcome, Some(&headers))
}

async fn browser_body(request: Request) -> Result<(HeaderMap, Bytes), BrowserRejection> {
    let (parts, bytes) = browser_parts(request).await?;
    Ok((parts.headers, bytes))
}

async fn browser_parts(request: Request) -> Result<(Parts, Bytes), BrowserRejection> {
    let (parts, body) = request.into_parts();
    // Both references are parsed even if only one kind is selected.
    cookies::validate(&parts.headers)?;
    let bytes = to_bytes(body, 16 * 1024)
        .await
        .map_err(|_| invalid_request())?;
    Ok((parts, bytes))
}

fn finalized(outcome: BrowserCompletion) -> Result<Response, BrowserRejection> {
    finalize_attempt(outcome, None)
}

fn finalize_attempt(
    outcome: BrowserCompletion,
    headers: Option<&HeaderMap>,
) -> Result<Response, BrowserRejection> {
    match outcome {
        BrowserCompletion::PendingFactor => Ok((
            StatusCode::ACCEPTED,
            Json(json!({"state":"mfa_required","method":"totp"})),
        )
            .into_response()),
        BrowserCompletion::Authenticated {
            reference,
            user,
            return_to,
            remaining,
            recommend_totp,
        } => {
            let user: crate::handlers::user::UserResponse = (*user).into();
            let mut result = json!({
                "state":"authenticated", "user":user, "return_to":return_to,
            });
            if recommend_totp {
                result["recommend_totp"] = json!(true);
            }
            let mut response = Json(result).into_response();
            cookies::set(&mut response, ReferenceKind::Session, &reference, remaining)?;
            cookies::clear_completed(&mut response, headers)?;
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
    context: &BrowserHttpContext,
    state: &AppState,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, BrowserRejection> {
    let Ok(body) = object_body::<MfaBody>(body) else {
        return authenticator::change(context, headers, body, BrowserOperation::Mfa).await;
    };
    let (reference, proof) = request_proof(headers, BrowserOperation::Mfa)?;
    let outcome = context
        .service
        .mfa(&state.command_service, &reference, proof, &body.code)
        .await?;
    finalize_attempt(outcome, Some(headers))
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
    if context.replicated_account() && headers.contains_key(header::AUTHORIZATION) {
        return Err(invalid_request());
    }
    let (reference, proof) = request_proof(headers, operation)?;
    context
        .service
        .lifecycle(operation, &reference, proof, context.replicated_account())
        .await?;
    // Termination is authoritative; a delayed response must not overwrite
    // the same-name cookie issued by a newer sign-in in another tab.
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepUpBody {
    code: Option<String>,
    email: Option<String>,
    password: Option<String>,
}

async fn step_up(
    context: &BrowserHttpContext,
    source: Result<std::net::IpAddr, BrowserRejection>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, BrowserRejection> {
    if context.replicated_account() && headers.contains_key(header::AUTHORIZATION) {
        return Err(invalid_request());
    }
    let body: StepUpBody = object_body(body)?;
    let (reference, proof) = request_proof(headers, BrowserOperation::StepUp)?;
    let verified_at = match (body.code, body.email, body.password) {
        (Some(code), None, None)
            if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            context
                .service
                .step_up_totp(&reference, proof, &code, context.replicated_account())
                .await?
        }
        (None, Some(email), Some(password))
            if !email.trim().is_empty()
                && !password.trim().is_empty()
                && password.len() <= 4096 =>
        {
            let source = source?;
            context
                .service
                .step_up_password(
                    &reference,
                    proof,
                    &email,
                    &password,
                    context.replicated_account(),
                    || async {
                        context
                            .limiter
                            .admit_browser_password(source, &email)
                            .await
                            .map_err(guard::admission_error)
                    },
                )
                .await?
        }
        _ => return Err(invalid_request()),
    };
    Ok(Json(json!({
        "step_up_verified_at": verified_at.to_rfc3339(),
        "max_age_secs": browser_session_proof::step_up::STEP_UP_MAX_AGE_SECS,
    }))
    .into_response())
}

async fn account(
    service: &BrowserSessionUseCase,
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Response, BrowserRejection> {
    let (reference, proof) = request_proof(headers, BrowserOperation::Account)?;
    let user = service
        .account(&state.command_service, &reference, proof)
        .await?;
    Ok(account_response(user))
}

#[cfg(test)]
mod tests {
    use super::{object_body, BrowserRejection, ChallengeBody, EmptyBody, MfaBody, PasswordBody};
    use axum::{
        body::to_bytes,
        http::{header, StatusCode},
        response::IntoResponse,
    };
    use iam_domain::port::browser_session::BrowserSessionError;
    use serde_json::json;

    #[test]
    fn browser_session_errors_are_uniform_and_never_cacheable() {
        for error in [
            BrowserSessionError::InvalidRequest,
            BrowserSessionError::SessionUnavailable,
            BrowserSessionError::FlowUnavailable,
            BrowserSessionError::InvalidCredentials,
            BrowserSessionError::InvalidCode,
            BrowserSessionError::ProviderCancelled,
            BrowserSessionError::ProviderAuthenticationFailed,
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
        assert!(serde_json::from_str::<MfaBody>("{}").is_err());
        assert!(serde_json::from_str::<EmptyBody>("{}").is_ok());
        for body in [
            r#"{"user_id":"client"}"#,
            r#"{"return_to":"/status"}"#,
            "null",
            "[]",
        ] {
            assert!(serde_json::from_str::<EmptyBody>(body).is_err());
        }
    }

    #[tokio::test]
    async fn mutating_dpop_boundary_enforces_payload_hash_and_preserves_body() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        let body = br#"{"code":"123456"}"#;
        let header = URL_SAFE_NO_PAD.encode(r#"{"typ":"dpop+jwt","alg":"ES256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(
            json!({
                "htm": "POST",
                "htu": "https://iam.example.invalid/iam/api/browser/mfa",
                "iat": 1,
                "jti": "jti-fixture-12345678",
                "nonce": "nonce-fixture",
                "payload_hash": browser_session_proof::sha256_body_claim(body),
            })
            .to_string(),
        );
        let sig = URL_SAFE_NO_PAD.encode([1_u8; 64]);
        let proof = format!("{header}.{payload}.{sig}");

        let ok_req = axum::extract::Request::post("/api/browser/mfa")
            .header("dpop", &proof)
            .body(axum::body::Body::from(body.as_slice()))
            .expect("req");
        let passed = super::enforce_mutating_dpop_payload_hash(ok_req)
            .await
            .expect("matching payload_hash");
        let buffered = to_bytes(passed.into_body(), 1024).await.expect("bytes");
        assert_eq!(buffered.as_ref(), body);

        let tampered_req = axum::extract::Request::post("/api/browser/mfa")
            .header("dpop", &proof)
            .body(axum::body::Body::from(&br#"{"code":"999999"}"#[..]))
            .expect("req");
        assert!(super::enforce_mutating_dpop_payload_hash(tampered_req)
            .await
            .is_err());

        let get_req = axum::extract::Request::get("/api/browser/account")
            .body(axum::body::Body::empty())
            .expect("req");
        assert!(super::enforce_mutating_dpop_payload_hash(get_req)
            .await
            .is_ok());

        let unsigned_post = axum::extract::Request::post("/api/browser/challenge")
            .body(axum::body::Body::from(&b"{}"[..]))
            .expect("req");
        assert!(super::enforce_mutating_dpop_payload_hash(unsigned_post)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn response_policy_enforces_no_store_on_verify_and_password_routes() {
        use axum::{middleware, routing::get, Router};
        use tower::ServiceExt as _;

        let app = Router::new()
            .route("/api/auth/verify", get(|| async { "ok" }))
            .route("/iam/api/auth/verify", get(|| async { "ok" }))
            .route("/api/auth/password/reset-confirm", get(|| async { "ok" }))
            .route(
                "/iam/api/auth/password/reset-request",
                get(|| async { "ok" }),
            )
            .route("/api/public/status", get(|| async { "ok" }))
            .layer(middleware::from_fn(super::response_policy));

        for protected in [
            "/api/auth/verify",
            "/iam/api/auth/verify",
            "/api/auth/password/reset-confirm",
            "/iam/api/auth/password/reset-request",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    axum::extract::Request::get(protected)
                        .body(axum::body::Body::empty())
                        .expect("req"),
                )
                .await
                .expect("resp");
            assert_eq!(
                resp.headers()[header::CACHE_CONTROL],
                "no-store",
                "{protected}"
            );
            assert_eq!(
                resp.headers()[header::REFERRER_POLICY],
                "no-referrer",
                "{protected}"
            );
        }
        let public = app
            .oneshot(
                axum::extract::Request::get("/api/public/status")
                    .body(axum::body::Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert!(public.headers().get(header::CACHE_CONTROL).is_none());
    }
}

#[cfg(test)]
#[path = "tests/step_up_stub.rs"]
mod step_up_tests;
