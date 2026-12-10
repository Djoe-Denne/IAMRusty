use super::{auth_routes, replicated_browser_routes, session_liveness_routes, SERVICE_PREFIX};
use crate::{
    configure_internal_service_token, PlatformIssuer, SessionFallback, SessionFallbackLimits,
};
use async_trait::async_trait;
use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use axum::{Extension, Router};
use iam_domain::port::session_fallback::{
    BrowserSessionView, ReservedCompletion, ReservedSessionChecker,
};
use rustycog::command::{CommandRegistry, GenericCommandService};
use rustycog::config::{AuthConfig, JwtAuthConfig, MeshAuthConfig};
use rustycog::http::{
    AppState, PeerClientCertificate, RouteBuilder, SessionLivenessChecker, SessionLivenessDecision,
    SessionLivenessError, SessionLivenessOutcome, SessionLivenessQuery, UserIdExtractor,
};
use rustycog::permission::InMemoryPermissionChecker;
use serde_json::{json, Value};
use std::{
    future::{poll_fn, Future},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::Poll,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, Semaphore},
    time::timeout,
};
use tower::ServiceExt;
use uuid::Uuid;

const ISSUER: &str = "https://platform.example/iam";
const ORDINARY_PATH: &str = "/iam/internal/auth/session-liveness";
const RESERVED_PATH: &str = "/iam/internal/auth/session-liveness/fallback";
const BROWSER_RESERVED_PATH: &str = "/iam/internal/auth/browser-session/fallback";
const ORDINARY_HEADER: &str = "x-iam-internal-token";
const RESERVED_HEADER: &str = "x-iam-session-fallback-token";
// Reuse the HTTP library unit fixtures' process-wide OnceLock value.
const ORDINARY_TOKEN: &str = "iam-handler-unit-token";
const RESERVED_TOKEN: &str = "reserved-route-test-token-distinct";
const CHECKPOINT_TOKEN: &str = "checkpoint-route-test-token-distinct";
const SPACING: Duration = Duration::from_millis(25);
const RESPONSE_BUDGET: Duration = Duration::from_millis(400);
const TEST_GUARD: Duration = Duration::from_secs(2);

struct LiveChecker;

#[async_trait]
impl SessionLivenessChecker for LiveChecker {
    async fn check(
        &self,
        _query: &SessionLivenessQuery,
    ) -> Result<SessionLivenessOutcome, SessionLivenessError> {
        Ok(SessionLivenessOutcome::with_current_epoch(
            SessionLivenessDecision::Live,
            3,
        ))
    }
}

fn app_state() -> AppState {
    let commands = Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new())));
    let extractor = UserIdExtractor::from_resolved_secret("unused-route-fixture-hs256-secret")
        .expect("build fixture verifier");
    AppState::new(
        commands,
        extractor,
        Arc::new(InMemoryPermissionChecker::new()),
    )
}

#[tokio::test]
async fn browser_profile_has_no_legacy_credential_or_provider_mutation_routes() {
    let browser = auth_routes(RouteBuilder::new(app_state()), true).into_router();
    let compatibility = auth_routes(RouteBuilder::new(app_state()), false).into_router();
    for (method, path) in [
        (Method::POST, "/api/auth/login"),
        (Method::POST, "/api/auth/signup"),
        (Method::POST, "/api/auth/complete-registration"),
        (Method::POST, "/api/auth/provider-signup/confirm"),
        (Method::POST, "/api/token/refresh"),
        (Method::GET, "/api/auth/github/login"),
        (Method::GET, "/api/auth/github/signup"),
        (Method::GET, "/api/auth/github/link"),
        (Method::GET, "/api/auth/github/relink-start"),
        (Method::GET, "/api/auth/github/relink-callback"),
        (Method::GET, "/api/auth/gitlab/relink-callback"),
    ] {
        let request = || {
            Request::builder()
                .method(method.clone())
                .uri(path)
                .body(Body::empty())
                .expect("valid fixture request")
        };
        let browser_response = browser.clone().oneshot(request()).await.unwrap();
        let compatibility_response = compatibility.clone().oneshot(request()).await.unwrap();
        assert_eq!(browser_response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_ne!(
            compatibility_response.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    let reset = browser
        .oneshot(request(
            "/api/auth/password/reset-request",
            &[],
            "{}".into(),
        ))
        .await
        .unwrap();
    assert!(reset.status().is_client_error());
    assert_ne!(reset.status(), StatusCode::NOT_FOUND);
}

fn registered_routes(
    ordinary: Arc<dyn SessionLivenessChecker>,
    fallback: Option<SessionFallback>,
) -> Router {
    configure_internal_service_token(ORDINARY_TOKEN);
    let issuer = PlatformIssuer::new(ISSUER.to_owned()).expect("build fixture issuer");
    let fallback = fallback.map(Arc::new);
    let builder = session_liveness_routes(RouteBuilder::new(app_state()), fallback.clone());
    let builder = match fallback {
        Some(lane) => replicated_browser_routes(builder, Some(lane)),
        None => builder,
    };
    Router::new().nest(
        SERVICE_PREFIX,
        builder
            .into_router()
            .layer(Extension(issuer))
            .layer(Extension(ordinary)),
    )
}

fn current_query(subject: Uuid) -> Value {
    json!({"issuer": ISSUER, "subject": subject, "auth_epoch": "3"})
}

fn request(path: &str, credentials: &[(&str, &str)], body: String) -> Request<Body> {
    let mut builder = Request::post(path).header(header::CONTENT_TYPE, "application/json");
    for &(name, value) in credentials {
        builder = builder.header(name, value);
    }
    builder.body(Body::from(body)).expect("build request")
}

#[tokio::test]
async fn legacy_registration_accepts_the_ordinary_workload() {
    let response = registered_routes(Arc::new(LiveChecker), None)
        .oneshot(request(
            ORDINARY_PATH,
            &[(ORDINARY_HEADER, ORDINARY_TOKEN)],
            current_query(Uuid::new_v4()).to_string(),
        ))
        .await
        .expect("ordinary route response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn reserved_route_is_absent_without_opt_in() {
    let response = registered_routes(Arc::new(LiveChecker), None)
        .oneshot(request(
            RESERVED_PATH,
            &[(RESERVED_HEADER, RESERVED_TOKEN)],
            current_query(Uuid::new_v4()).to_string(),
        ))
        .await
        .expect("default route response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn reserved_route_should_accept_the_opted_in_workload() {
    let fixture = Fixture::new(1, Vec::new());
    let subject = Uuid::new_v4();
    let response = fixture
        .router
        .clone()
        .oneshot(request(
            RESERVED_PATH,
            &[(RESERVED_HEADER, RESERVED_TOKEN)],
            current_query(subject).to_string(),
        ))
        .await
        .expect("reserved route response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "opted-in reserved route should return an authoritative decision"
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 1024)
        .await
        .expect("read reserved decision");
    let decision: Value = serde_json::from_slice(&bytes).expect("parse reserved decision");
    assert_eq!(decision, json!({"decision": "live", "current_epoch": "3"}));
    assert_eq!(fixture.reserved.entries(), [subject]);
    assert_eq!(fixture.ordinary.entry_count(), 0);
}

struct RecordingChecker {
    unconfirmed: AtomicBool,
    entries: Mutex<Vec<Uuid>>,
    blocked: Vec<Uuid>,
    entered: mpsc::UnboundedSender<Uuid>,
    finished: mpsc::UnboundedSender<Uuid>,
    release: Semaphore,
}

impl RecordingChecker {
    fn entry_count(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    fn entries(&self) -> Vec<Uuid> {
        self.entries.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionLivenessChecker for RecordingChecker {
    async fn check(
        &self,
        query: &SessionLivenessQuery,
    ) -> Result<SessionLivenessOutcome, SessionLivenessError> {
        self.entries.lock().unwrap().push(query.subject);
        let _ = self.entered.send(query.subject);
        if self.blocked.contains(&query.subject) {
            self.release.acquire().await.unwrap().forget();
        }
        let _ = self.finished.send(query.subject);
        LiveChecker.check(query).await
    }
}

#[async_trait]
impl ReservedSessionChecker for RecordingChecker {
    async fn check_reserved(
        &self,
        query: &SessionLivenessQuery,
        _deadline: Instant,
    ) -> ReservedCompletion {
        let result = self.check(query).await;
        if self.unconfirmed.load(Ordering::Relaxed) {
            ReservedCompletion::Unconfirmed
        } else {
            ReservedCompletion::Drained(result)
        }
    }

    async fn lookup_browser_reserved(
        &self,
        issuer: &str,
        digest: &str,
        confirming_logout: bool,
        _deadline: Instant,
    ) -> ReservedCompletion<BrowserSessionView> {
        assert_eq!(issuer, ISSUER);
        assert_eq!(digest, "ab".repeat(32));
        assert!(!confirming_logout);
        let subject = Uuid::from_u128(42);
        self.entries.lock().unwrap().push(subject);
        let now = chrono::Utc::now();
        ReservedCompletion::Drained(Ok(BrowserSessionView {
            issuer: issuer.to_owned(),
            user_id: subject,
            auth_epoch: 7,
            public_jwk: "{}".to_owned(),
            expires_at: now + chrono::TimeDelta::hours(12),
            idle_expires_at: now + chrono::TimeDelta::minutes(30),
        }))
    }
}

struct Fixture {
    router: Router,
    ordinary: Arc<RecordingChecker>,
    reserved: Arc<RecordingChecker>,
    entered: mpsc::UnboundedReceiver<Uuid>,
    finished: mpsc::UnboundedReceiver<Uuid>,
    clock: Arc<Mutex<Instant>>,
}

impl Fixture {
    fn new(concurrency: usize, blocked: Vec<Uuid>) -> Self {
        let (entered_tx, entered) = mpsc::unbounded_channel();
        let (finished_tx, finished) = mpsc::unbounded_channel();
        let reserved = Arc::new(RecordingChecker {
            unconfirmed: AtomicBool::new(false),
            entries: Mutex::new(Vec::new()),
            blocked,
            entered: entered_tx,
            finished: finished_tx,
            release: Semaphore::new(0),
        });
        let (ordinary_entered, _) = mpsc::unbounded_channel();
        let (ordinary_finished, _) = mpsc::unbounded_channel();
        let ordinary = Arc::new(RecordingChecker {
            unconfirmed: AtomicBool::new(false),
            entries: Mutex::new(Vec::new()),
            blocked: Vec::new(),
            entered: ordinary_entered,
            finished: ordinary_finished,
            release: Semaphore::new(0),
        });
        let clock = Arc::new(Mutex::new(Instant::now()));
        let time = Arc::clone(&clock);
        let fallback = SessionFallback::new(
            RESERVED_TOKEN.to_owned(),
            ORDINARY_TOKEN,
            Some(CHECKPOINT_TOKEN),
            SessionFallbackLimits {
                concurrency,
                spacing: SPACING,
                response_budget: RESPONSE_BUDGET,
                response_margin: Duration::from_millis(20),
            },
            reserved.clone(),
        )
        .expect("configure reserved lane")
        .with_test_clock(Arc::new(move || *time.lock().unwrap()));
        let router = registered_routes(ordinary.clone(), Some(fallback));
        Self {
            router,
            ordinary,
            reserved,
            entered,
            finished,
            clock,
        }
    }

    fn advance(&self, elapsed: Duration) {
        *self.clock.lock().unwrap() += elapsed;
    }
}

#[tokio::test]
async fn browser_fallback_requires_the_private_lane_and_shares_its_dispatch_limit() {
    let fixture = Fixture::new(1, Vec::new());
    let query = json!({"digest": "ab".repeat(32)});
    let call = |token, body: &Value, with_peer| {
        let mut request = request(
            BROWSER_RESERVED_PATH,
            &[(RESERVED_HEADER, token)],
            body.to_string(),
        );
        if with_peer {
            // This handler test starts at the listener's verified-peer extension.
            request
                .extensions_mut()
                .insert(PeerClientCertificate { der: Vec::new() });
        }
        request
    };
    for (request, expected) in [
        (call(RESERVED_TOKEN, &query, false), StatusCode::FORBIDDEN),
        (call(ORDINARY_TOKEN, &query, true), StatusCode::FORBIDDEN),
        (
            call(RESERVED_TOKEN, &json!({"digest": "bad"}), true),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(status(fixture.router.clone(), request).await, expected);
    }
    assert_eq!(fixture.reserved.entry_count(), 0);

    let response = fixture
        .router
        .clone()
        .oneshot(call(RESERVED_TOKEN, &query, true))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let view: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(view["user_id"], Uuid::from_u128(42).to_string());
    assert_eq!(view["auth_epoch"], 7);
    assert_eq!(view.as_object().unwrap().len(), 6);

    let legacy = request(
        RESERVED_PATH,
        &[(RESERVED_HEADER, RESERVED_TOKEN)],
        current_query(Uuid::new_v4()).to_string(),
    );
    assert_eq!(
        status(fixture.router, legacy).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(fixture.reserved.entry_count(), 1);
    assert_eq!(fixture.ordinary.entry_count(), 0);
}

#[tokio::test]
async fn replicated_account_requires_the_exact_gateway_principal_and_browser_marker() {
    let router = mesh_account_route();
    let gateway = peer_certificate("envoy-mesh");
    let other_peer = peer_certificate("other-workload");
    let subject = Uuid::new_v4().to_string();
    let make_request = |path, issuer, marker, peer: Option<&PeerClientCertificate>, body| {
        let mut builder = Request::get(path)
            .header("x-principal-iss", issuer)
            .header("x-principal-sub", &subject);
        if let Some(marker) = marker {
            builder = builder.header("x-principal-browser-session", marker);
        }
        let mut request = builder
            .body(Body::from(body))
            .expect("fixture account request");
        if let Some(peer) = peer {
            request.extensions_mut().insert(peer.clone());
        }
        request
    };
    let path = "/api/browser/account";
    for (request, expected) in [
        (
            make_request(path, ISSUER, Some("verified"), None, ""),
            StatusCode::UNAUTHORIZED,
        ),
        (
            make_request(path, ISSUER, Some("verified"), Some(&other_peer), ""),
            StatusCode::UNAUTHORIZED,
        ),
        (
            make_request(path, ISSUER, None, Some(&gateway), ""),
            StatusCode::UNAUTHORIZED,
        ),
        (
            make_request(
                path,
                "https://foreign.example.invalid",
                Some("verified"),
                Some(&gateway),
                "",
            ),
            StatusCode::UNAUTHORIZED,
        ),
        (
            make_request(
                "/api/browser/account?query",
                ISSUER,
                Some("verified"),
                Some(&gateway),
                "",
            ),
            StatusCode::UNAUTHORIZED,
        ),
        (
            make_request(
                path,
                ISSUER,
                Some("verified"),
                Some(&gateway),
                "unexpected body",
            ),
            StatusCode::BAD_REQUEST,
        ),
        // The guard succeeds. The test registry has no GetUserCommand handler.
        (
            make_request(path, ISSUER, Some("verified"), Some(&gateway), ""),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ] {
        assert_eq!(status(router.clone(), request).await, expected);
    }
}

fn mesh_account_route() -> Router {
    let auth = AuthConfig {
        jwt: JwtAuthConfig {
            platform_issuer: Some(ISSUER.into()),
            allow_historical_platform_issuer: Some(false),
            audience: Some("fixture".into()),
            jwks_url: Some("http://127.0.0.1:9/iam/.well-known/jwks.json".into()),
            ..JwtAuthConfig::default()
        },
        mesh: MeshAuthConfig {
            trusted_gateway_san: "envoy-mesh".into(),
        },
        ..AuthConfig::default()
    };
    let state = AppState::new(
        Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
        UserIdExtractor::new(auth).expect("fixture mesh verifier"),
        Arc::new(InMemoryPermissionChecker::new()),
    );
    replicated_browser_routes(RouteBuilder::new(state), None)
        .into_router()
        .layer(Extension(
            PlatformIssuer::new(ISSUER.to_owned()).expect("fixture issuer"),
        ))
}

fn peer_certificate(san: &str) -> PeerClientCertificate {
    let certificate =
        rcgen::generate_simple_self_signed(vec![san.to_owned()]).expect("fixture certificate");
    PeerClientCertificate {
        der: certificate.cert.der().to_vec(),
    }
}

async fn expect_event(events: &mut mpsc::UnboundedReceiver<Uuid>, subject: Uuid) {
    let observed = timeout(TEST_GUARD, events.recv())
        .await
        .expect("writer event");
    assert_eq!(observed, Some(subject));
}

async fn status(router: Router, request: Request<Body>) -> StatusCode {
    timeout(TEST_GUARD, router.oneshot(request))
        .await
        .expect("expected prompt response")
        .unwrap()
        .status()
}

async fn reserved_status(router: Router, subject: Uuid) -> StatusCode {
    status(router, reserved_request(subject)).await
}

fn reserved_request(subject: Uuid) -> Request<Body> {
    request(
        RESERVED_PATH,
        &[(RESERVED_HEADER, RESERVED_TOKEN)],
        current_query(subject).to_string(),
    )
}

async fn assert_immediate_refusal(router: Router, subject: Uuid) {
    let mut response = std::pin::pin!(router.oneshot(reserved_request(subject)));
    let status = poll_fn(|cx| match response.as_mut().poll(cx) {
        Poll::Ready(result) => Poll::Ready(result.unwrap().status()),
        Poll::Pending => panic!("in-memory capacity refusal waited"),
    })
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn reserved_concurrency_is_shared_and_ordinary_checks_are_independent() {
    let [first, second, refused, ordinary, recovery] = std::array::from_fn(|_| Uuid::new_v4());
    let mut fixture = Fixture::new(2, vec![first, second]);
    let worker_a = fixture.router.clone();
    let worker_b = fixture.router.clone();

    let pending_a = tokio::spawn(reserved_status(worker_a.clone(), first));
    expect_event(&mut fixture.entered, first).await;
    fixture.advance(SPACING);
    let pending_b = tokio::spawn(reserved_status(worker_b.clone(), second));
    expect_event(&mut fixture.entered, second).await;
    fixture.advance(SPACING);

    assert_immediate_refusal(worker_a, refused).await;
    assert_eq!(fixture.reserved.entries(), [first, second]);
    assert_eq!(fixture.ordinary.entry_count(), 0);
    let legacy = request(
        ORDINARY_PATH,
        &[(ORDINARY_HEADER, ORDINARY_TOKEN)],
        current_query(ordinary).to_string(),
    );
    assert_eq!(status(fixture.router.clone(), legacy).await, StatusCode::OK);
    assert_eq!(fixture.ordinary.entries(), [ordinary]);
    assert_eq!(fixture.reserved.entries(), [first, second]);

    fixture.reserved.release.add_permits(2);
    assert_eq!(pending_a.await.unwrap(), StatusCode::OK);
    assert_eq!(pending_b.await.unwrap(), StatusCode::OK);
    assert_eq!(reserved_status(worker_b, recovery).await, StatusCode::OK);
    assert_eq!(fixture.reserved.entries(), [first, second, recovery]);
    assert_eq!(fixture.ordinary.entries(), [ordinary]);
}

#[tokio::test]
async fn reserved_pacing_is_shared_with_free_slots_and_does_not_bank_credits() {
    let [first, early, boundary, after_idle, burst] = std::array::from_fn(|_| Uuid::new_v4());
    let fixture = Fixture::new(2, Vec::new());
    let worker_a = fixture.router.clone();
    let worker_b = fixture.router.clone();
    assert_eq!(
        reserved_status(worker_a.clone(), first).await,
        StatusCode::OK
    );
    fixture.advance(
        SPACING
            .checked_sub(Duration::from_millis(1))
            .expect("probe must precede the spacing boundary by one millisecond"),
    );
    assert_immediate_refusal(worker_b.clone(), early).await;
    assert_eq!(fixture.reserved.entries(), [first]);
    fixture.advance(Duration::from_millis(1));
    assert_eq!(
        reserved_status(worker_b.clone(), boundary).await,
        StatusCode::OK
    );
    fixture.advance(SPACING * 10);
    assert_eq!(reserved_status(worker_a, after_idle).await, StatusCode::OK);
    assert_immediate_refusal(worker_b, burst).await;
    assert_eq!(fixture.reserved.entries(), [first, boundary, after_idle]);
    assert_eq!(fixture.ordinary.entry_count(), 0);
}

#[tokio::test]
async fn reserved_rejects_credentials_and_invalid_input_before_admission() {
    let fixture = Fixture::new(1, Vec::new());
    let subject = Uuid::new_v4();
    let valid_query = current_query(subject).to_string();
    let valid_credential = [(RESERVED_HEADER, RESERVED_TOKEN)];
    let invalid_credentials: &[&[(&str, &str)]] = &[
        &[],
        &[(RESERVED_HEADER, "different-workload-token")],
        &[(RESERVED_HEADER, ORDINARY_TOKEN)],
        &[(ORDINARY_HEADER, ORDINARY_TOKEN)],
        &[(RESERVED_HEADER, CHECKPOINT_TOKEN)],
        &[("x-iam-checkpoint-token", CHECKPOINT_TOKEN)],
        &[
            (RESERVED_HEADER, RESERVED_TOKEN),
            (RESERVED_HEADER, RESERVED_TOKEN),
        ],
    ];
    for credentials in invalid_credentials {
        let denied = request(RESERVED_PATH, credentials, valid_query.clone());
        assert_eq!(
            status(fixture.router.clone(), denied).await,
            StatusCode::FORBIDDEN
        );
    }
    let malformed_unauthenticated = request(RESERVED_PATH, &[], "{".to_owned());
    assert_eq!(
        status(fixture.router.clone(), malformed_unauthenticated).await,
        StatusCode::FORBIDDEN
    );
    for invalid_body in [
        "{".to_owned(),
        json!({"issuer": ISSUER, "subject": "invalid", "auth_epoch": "3"}).to_string(),
        json!({"issuer": ISSUER, "subject": subject, "auth_epoch": null}).to_string(),
        json!({"issuer": ISSUER, "subject": subject, "auth_epoch": "03"}).to_string(),
        format!("{}{}", " ".repeat(1024), valid_query),
    ] {
        let denied = request(RESERVED_PATH, &valid_credential, invalid_body);
        assert_eq!(
            status(fixture.router.clone(), denied).await,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(fixture.reserved.entry_count(), 0);
    assert_eq!(fixture.ordinary.entry_count(), 0);
    assert_eq!(
        reserved_status(fixture.router.clone(), subject).await,
        StatusCode::OK
    );
    assert_eq!(fixture.reserved.entries(), [subject]);
    assert_eq!(fixture.ordinary.entry_count(), 0);
}

#[tokio::test]
async fn reserved_path_is_exact_and_does_not_consult_writer_for_other_issuers() {
    let fixture = Fixture::new(1, Vec::new());
    let subject = Uuid::new_v4();
    let credential = [(RESERVED_HEADER, RESERVED_TOKEN)];
    let mut non_post = reserved_request(subject);
    *non_post.method_mut() = Method::GET;
    assert_eq!(
        status(fixture.router.clone(), non_post).await,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let alternate_path = request(
        "/iam/internal/auth/session-liveness/fallback/",
        &credential,
        current_query(subject).to_string(),
    );
    assert_eq!(
        status(fixture.router.clone(), alternate_path).await,
        StatusCode::NOT_FOUND
    );
    let legacy = request(
        ORDINARY_PATH,
        &credential,
        current_query(subject).to_string(),
    );
    assert_eq!(
        status(fixture.router.clone(), legacy).await,
        StatusCode::FORBIDDEN
    );

    let query = json!({"issuer": "https://organization.example/iam", "subject": subject});
    let response = fixture
        .router
        .clone()
        .oneshot(request(RESERVED_PATH, &credential, query.to_string()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"decision": "not_applicable"})
    );
    assert_eq!(fixture.reserved.entry_count(), 0);
    assert_eq!(fixture.ordinary.entry_count(), 0);
    assert_eq!(
        reserved_status(fixture.router, subject).await,
        StatusCode::OK
    );
    assert_eq!(fixture.reserved.entries(), [subject]);
}

#[tokio::test]
async fn cancelling_http_waiter_retains_slot_until_checker_finishes() {
    let [first, refused, recovery] = std::array::from_fn(|_| Uuid::new_v4());
    let mut fixture = Fixture::new(1, vec![first]);
    let waiter = tokio::spawn(reserved_status(fixture.router.clone(), first));
    expect_event(&mut fixture.entered, first).await;
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    fixture.advance(SPACING);

    assert_immediate_refusal(fixture.router.clone(), refused).await;
    assert_eq!(fixture.reserved.entries(), [first]);
    assert!(fixture.finished.try_recv().is_err());

    // The current-thread test runtime cannot switch tasks between the
    // completion event and the checker returning its ready response.
    fixture.reserved.release.add_permits(1);
    expect_event(&mut fixture.finished, first).await;
    assert_eq!(
        reserved_status(fixture.router.clone(), recovery).await,
        StatusCode::OK
    );
    assert_eq!(fixture.reserved.entries(), [first, recovery]);
}

#[tokio::test]
async fn timed_out_response_retains_slot_until_checker_finishes() {
    let [first, refused, recovery] = std::array::from_fn(|_| Uuid::new_v4());
    let mut fixture = Fixture::new(1, vec![first]);
    let waiter = tokio::spawn(reserved_status(fixture.router.clone(), first));
    expect_event(&mut fixture.entered, first).await;
    assert_eq!(waiter.await.unwrap(), StatusCode::SERVICE_UNAVAILABLE);
    fixture.advance(SPACING);

    assert_immediate_refusal(fixture.router.clone(), refused).await;
    assert_eq!(fixture.reserved.entries(), [first]);
    assert!(fixture.finished.try_recv().is_err());
    fixture.reserved.release.add_permits(1);
    expect_event(&mut fixture.finished, first).await;
    assert_eq!(
        reserved_status(fixture.router.clone(), recovery).await,
        StatusCode::OK
    );
    assert_eq!(fixture.reserved.entries(), [first, recovery]);
}

#[tokio::test]
async fn unconfirmed_reserved_completion_permanently_withholds_the_permit() {
    let [first, refused, ordinary] = std::array::from_fn(|_| Uuid::new_v4());
    let fixture = Fixture::new(1, Vec::new());
    fixture.reserved.unconfirmed.store(true, Ordering::Relaxed);
    assert_eq!(
        reserved_status(fixture.router.clone(), first).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    fixture.reserved.unconfirmed.store(false, Ordering::Relaxed);
    fixture.advance(SPACING);
    assert_immediate_refusal(fixture.router.clone(), refused).await;
    assert_eq!(fixture.reserved.entries(), [first]);
    let legacy = request(
        ORDINARY_PATH,
        &[(ORDINARY_HEADER, ORDINARY_TOKEN)],
        current_query(ordinary).to_string(),
    );
    assert_eq!(status(fixture.router, legacy).await, StatusCode::OK);
    assert_eq!(fixture.ordinary.entries(), [ordinary]);
}
