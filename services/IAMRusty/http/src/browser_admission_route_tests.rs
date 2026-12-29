use super::{auth_routes, internal_routes, replicated_browser_routes, SERVICE_PREFIX};
use crate::{PlatformIssuer, SessionCheckpoint, SessionFallback, SessionFallbackLimits};
use async_trait::async_trait;
use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use axum::{Extension, Router};
use iam_domain::port::session_fallback::{
    BrowserSessionView, ReservedCompletion, ReservedSessionChecker,
};
use rustycog::command::{CommandRegistry, GenericCommandService};
use rustycog::config::{AuthConfig, JwtAuthConfig, MeshAuthConfig};
use rustycog::http::{AppState, PeerClientCertificate, RouteBuilder, UserIdExtractor};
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
const RESERVED_PATH: &str = "/iam/internal/auth/browser-session/fallback";
const ORDINARY_HEADER: &str = "x-iam-internal-token";
const RESERVED_HEADER: &str = "x-iam-session-fallback-token";
// Reuse the HTTP library unit fixtures' process-wide OnceLock value.
const ORDINARY_TOKEN: &str = "iam-handler-unit-token";
const RESERVED_TOKEN: &str = "reserved-route-test-token-distinct";
const CHECKPOINT_TOKEN: &str = "checkpoint-route-test-token-distinct";
const SPACING: Duration = Duration::from_millis(25);
const RESPONSE_BUDGET: Duration = Duration::from_millis(400);
const TEST_GUARD: Duration = Duration::from_secs(2);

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
async fn retired_platform_user_routes_are_absent_in_all_profiles() {
    let browser = auth_routes(RouteBuilder::new(app_state())).into_router();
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
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .expect("valid fixture request");
        let browser_response = browser.clone().oneshot(request).await.unwrap();
        assert_eq!(browser_response.status(), StatusCode::NOT_FOUND, "{path}");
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

fn registered_routes(fallback: Option<SessionFallback>) -> Router {
    let issuer = PlatformIssuer::new(ISSUER.to_owned()).expect("build fixture issuer");
    let checkpoint = Arc::new(
        SessionCheckpoint::new(CHECKPOINT_TOKEN.into(), ORDINARY_TOKEN, |_| async { true })
            .expect("configure orthogonal checkpoint lane"),
    );
    let builder = internal_routes(RouteBuilder::new(app_state()), fallback.map(Arc::new), None);
    Router::new().nest(
        SERVICE_PREFIX,
        builder
            .into_router()
            .layer(Extension(issuer))
            .layer(Extension(Some(checkpoint))),
    )
}

#[tokio::test]
async fn internal_peer_san_guard_rejects_unverified_callers_even_with_valid_tokens() {
    let peers = crate::InternalPeerSans {
        hive: vec!["hive-service".into()],
        ext_authz: vec!["ext-authz".into()],
        telegraph: vec!["telegraph-service".into()],
        provider_token: Vec::new(),
        erasure: Vec::new(),
    };
    let issuer = PlatformIssuer::new(ISSUER.to_owned()).expect("issuer");
    let checkpoint = Arc::new(
        SessionCheckpoint::new(CHECKPOINT_TOKEN.into(), ORDINARY_TOKEN, |_| async { true })
            .expect("checkpoint"),
    );
    let app = Router::new().nest(
        SERVICE_PREFIX,
        internal_routes(
            super::organization_signer_routes(RouteBuilder::new(app_state()), Some(&peers)),
            None,
            Some(&peers),
        )
        .into_router()
        .layer(Extension(issuer))
        .layer(Extension(Some(checkpoint))),
    );
    for (path, header_name, token) in [
        (
            "/iam/internal/auth/session-liveness/checkpoint",
            "x-iam-checkpoint-token",
            CHECKPOINT_TOKEN,
        ),
        (
            "/iam/internal/organizations/00000000-0000-0000-0000-000000000001/signer/test",
            ORDINARY_HEADER,
            ORDINARY_TOKEN,
        ),
    ] {
        let resp = app
            .clone()
            .oneshot(request(path, &[(header_name, token)], "{}".into()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{path}");
    }
}

fn current_query(subject: Uuid) -> Value {
    let id = subject.simple();
    json!({"digest": format!("{id}{id}")})
}

fn request(path: &str, credentials: &[(&str, &str)], body: String) -> Request<Body> {
    let mut builder = Request::post(path).header(header::CONTENT_TYPE, "application/json");
    for &(name, value) in credentials {
        builder = builder.header(name, value);
    }
    builder.body(Body::from(body)).expect("build request")
}

#[tokio::test]
async fn retired_authority_routes_are_absent_with_browser_fallback_enabled() {
    let fixture = Fixture::new(1, Vec::new());
    for (path, credentials) in [
        (
            "/iam/internal/auth/session-liveness",
            [(ORDINARY_HEADER, ORDINARY_TOKEN)],
        ),
        (
            "/iam/internal/auth/session-liveness/fallback",
            [(RESERVED_HEADER, RESERVED_TOKEN)],
        ),
    ] {
        assert_eq!(
            status(
                fixture.router.clone(),
                request(path, &credentials, "{}".into())
            )
            .await,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn reserved_route_is_absent_without_opt_in() {
    let response = registered_routes(None)
        .oneshot(reserved_request(Uuid::new_v4()))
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
        .oneshot(reserved_request(subject))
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
    let view: Value = serde_json::from_slice(&bytes).expect("parse reserved session");
    assert_eq!(view["user_id"], subject.to_string());
    assert_eq!(view["issuer"], ISSUER);
    assert_eq!(view["auth_epoch"], 7);
    assert!(view.get("step_up_verified_at").is_some());
    assert_eq!(view.as_object().unwrap().len(), 7);
    assert_eq!(fixture.reserved.entries(), [subject]);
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
impl ReservedSessionChecker for RecordingChecker {
    async fn lookup_browser_reserved(
        &self,
        issuer: &str,
        digest: &str,
        confirming_logout: bool,
        _deadline: Instant,
    ) -> ReservedCompletion<BrowserSessionView> {
        assert_eq!(issuer, ISSUER);
        assert!(!confirming_logout);
        let subject = Uuid::parse_str(&digest[..32]).unwrap();
        self.entries.lock().unwrap().push(subject);
        let _ = self.entered.send(subject);
        if self.blocked.contains(&subject) {
            self.release.acquire().await.unwrap().forget();
        }
        let _ = self.finished.send(subject);
        if self.unconfirmed.load(Ordering::Relaxed) {
            return ReservedCompletion::Unconfirmed;
        }
        let now = chrono::Utc::now();
        ReservedCompletion::Drained(Ok(BrowserSessionView {
            issuer: issuer.to_owned(),
            user_id: subject,
            auth_epoch: 7,
            public_jwk: "{}".to_owned(),
            expires_at: now + chrono::TimeDelta::hours(12),
            idle_expires_at: now + chrono::TimeDelta::minutes(30),
            step_up_verified_at: Some(now),
        }))
    }
}

struct Fixture {
    router: Router,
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
        let router = registered_routes(Some(fallback));
        Self {
            router,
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
    let subject = Uuid::new_v4();
    for (request, expected) in [
        (
            request(
                RESERVED_PATH,
                &[(RESERVED_HEADER, RESERVED_TOKEN)],
                current_query(subject).to_string(),
            ),
            StatusCode::FORBIDDEN,
        ),
        (
            fallback_request(
                &[(RESERVED_HEADER, ORDINARY_TOKEN)],
                current_query(subject).to_string(),
            ),
            StatusCode::FORBIDDEN,
        ),
        (
            fallback_request(
                &[(RESERVED_HEADER, RESERVED_TOKEN)],
                json!({"digest": "bad"}).to_string(),
            ),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(status(fixture.router.clone(), request).await, expected);
    }
    assert_eq!(fixture.reserved.entry_count(), 0);

    assert_eq!(
        reserved_status(fixture.router.clone(), subject).await,
        StatusCode::OK
    );
    assert_eq!(
        reserved_status(fixture.router, Uuid::new_v4()).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(fixture.reserved.entries(), [subject]);
}

struct AccountCall<'a> {
    path: &'a str,
    iss: &'a str,
    subject: &'a str,
    marker: Option<&'a str>,
    body: &'a str,
}

async fn call_account_over_mtls(
    addr: std::net::SocketAddr,
    ca: &rcgen::Certificate,
    peer: &(rcgen::Certificate, rcgen::KeyPair),
    call: AccountCall<'_>,
) -> u16 {
    use std::fmt::Write as _;
    let mut raw = format!(
        "GET {} HTTP/1.1\r\nHost: iam-service\r\nx-principal-iss: {}\r\nx-principal-sub: {}\r\n",
        call.path, call.iss, call.subject
    );
    if let Some(m) = call.marker {
        let _ = write!(raw, "x-principal-browser-session: {m}\r\n");
    }
    if !call.body.is_empty() {
        let _ = write!(raw, "Content-Length: {}\r\n", call.body.len());
    }
    raw.push_str("Connection: close\r\n\r\n");
    raw.push_str(call.body);
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        peer.1.serialize_der(),
    ));
    crate::browser_session::account_tests::mtls_get(
        addr,
        ca.der().clone(),
        (peer.0.der().clone(), key),
        &raw,
    )
    .await
    .0
}

async fn write_pem_async(dir: &std::path::Path, name: &str, pem: &str) -> String {
    let p = dir.join(name);
    tokio::fs::write(&p, pem).await.expect("write pem");
    p.to_string_lossy().into_owned()
}

async fn start_account_mtls_server(
    dir: &std::path::Path,
) -> (
    rustycog::http::OwnedHttpServer,
    rustycog::http::WorkloadTlsReload,
    rcgen::Certificate,
    rcgen::KeyPair,
) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    tokio::fs::create_dir_all(dir).await.expect("temp dir");
    let (ca, ca_key) = new_test_ca();
    let (srv, srv_key) = sign_test_leaf(
        "iam-service",
        rcgen::ExtendedKeyUsagePurpose::ServerAuth,
        &ca,
        &ca_key,
    );
    let cfg = rustycog::config::ServerConfig {
        host: "127.0.0.1".into(),
        port: 0,
        tls_enabled: true,
        tls_port: 0,
        tls_cert_path: write_pem_async(dir, "s.crt", &srv.pem()).await,
        tls_key_path: write_pem_async(dir, "s.key", &srv_key.serialize_pem()).await,
        tls_client_ca_path: write_pem_async(dir, "ca.crt", &ca.pem()).await,
        tls_require_client_cert: true,
    };
    let (server, reload) = rustycog::http::start_workload_router_owned(
        mesh_account_route(),
        cfg.clone(),
        "iam-service",
        &cfg.tls_client_ca_path,
    )
    .await
    .expect("workload server");
    (server, reload, ca, ca_key)
}

async fn stop_mtls_server(mut server: rustycog::http::OwnedHttpServer, dir: &std::path::Path) {
    let now = tokio::time::Instant::now();
    server.request_shutdown(
        rustycog::http::HttpShutdownBudget::new(
            now + Duration::from_millis(50),
            now + Duration::from_secs(2),
        )
        .expect("budget"),
    );
    server.join().await.expect("clean shutdown");
    let _ = tokio::fs::remove_dir_all(dir).await;
}

#[tokio::test]
async fn replicated_account_requires_the_exact_gateway_principal_and_browser_marker() {
    let subject = Uuid::new_v4().to_string();
    let unauth = Request::get("/api/browser/account")
        .header("x-principal-iss", ISSUER)
        .header("x-principal-sub", &subject)
        .header("x-principal-browser-session", "verified")
        .body(Body::empty())
        .expect("req");
    assert_eq!(
        status(mesh_account_route(), unauth).await,
        StatusCode::FORBIDDEN
    );

    let dir = std::env::temp_dir().join(format!("iam-adm-{}", Uuid::new_v4()));
    let (server, _reload, ca, ca_key) = start_account_mtls_server(&dir).await;
    let addr = server.local_addrs()[0];
    let gw = sign_test_leaf(
        "envoy-mesh",
        rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        &ca,
        &ca_key,
    );
    let other = sign_test_leaf(
        "other-workload",
        rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        &ca,
        &ca_key,
    );
    let cases = [
        (
            &other,
            "/api/browser/account",
            ISSUER,
            Some("verified"),
            "",
            403,
        ),
        (&gw, "/api/browser/account", ISSUER, None, "", 401),
        (
            &gw,
            "/api/browser/account",
            "https://foreign.example.invalid",
            Some("verified"),
            "",
            401,
        ),
        (
            &gw,
            "/api/browser/account?query",
            ISSUER,
            Some("verified"),
            "",
            401,
        ),
        (
            &gw,
            "/api/browser/account",
            ISSUER,
            Some("verified"),
            "unexpected body",
            400,
        ),
        (
            &gw,
            "/api/browser/account",
            ISSUER,
            Some("verified"),
            "",
            503,
        ),
    ];
    for (peer, path, iss, marker, body, expected) in cases {
        let call = AccountCall {
            path,
            iss,
            subject: &subject,
            marker,
            body,
        };
        assert_eq!(
            call_account_over_mtls(addr, &ca, peer, call).await,
            expected
        );
    }
    stop_mtls_server(server, &dir).await;
}

#[tokio::test]
async fn workload_tls_live_rotation_and_expiry_telemetry_preserve_iam_admission() {
    let subject = Uuid::new_v4().to_string();
    let dir = std::env::temp_dir().join(format!("iam-rot-{}", Uuid::new_v4()));
    let (server, mut reload, ca, ca_key) = start_account_mtls_server(&dir).await;
    assert!(reload.workload_cert_expiry_seconds() > 0);
    assert!(reload.renew_at_unix_seconds() < reload.expires_at_unix_seconds());
    let addr = server.local_addrs()[0];
    let gw = sign_test_leaf(
        "envoy-mesh",
        rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        &ca,
        &ca_key,
    );
    let (next_srv, next_srv_key) = sign_test_leaf(
        "iam-service",
        rcgen::ExtendedKeyUsagePurpose::ServerAuth,
        &ca,
        &ca_key,
    );
    tokio::fs::write(dir.join("s.crt"), next_srv.pem())
        .await
        .expect("rotate cert");
    tokio::fs::write(dir.join("s.key"), next_srv_key.serialize_pem())
        .await
        .expect("rotate key");
    reload.reload().expect("hot reload short-lived cert");
    assert!(reload.workload_cert_expiry_seconds() > 0);
    let call = AccountCall {
        path: "/api/browser/account",
        iss: ISSUER,
        subject: &subject,
        marker: Some("verified"),
        body: "",
    };
    assert_eq!(call_account_over_mtls(addr, &ca, &gw, call).await, 503);
    stop_mtls_server(server, &dir).await;
}

fn new_test_ca() -> (rcgen::Certificate, rcgen::KeyPair) {
    let mut params = rcgen::CertificateParams::new(Vec::new()).expect("ca");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages.push(rcgen::KeyUsagePurpose::KeyCertSign);
    let key = rcgen::KeyPair::generate().expect("ca key");
    (params.self_signed(&key).expect("ca cert"), key)
}

fn sign_test_leaf(
    san: &str,
    eku: rcgen::ExtendedKeyUsagePurpose,
    ca: &rcgen::Certificate,
    ca_key: &rcgen::KeyPair,
) -> (rcgen::Certificate, rcgen::KeyPair) {
    let mut params = rcgen::CertificateParams::new(vec![san.to_owned()]).expect("leaf");
    let now = x509_parser::time::ASN1Time::now().to_datetime();
    params.not_before = now - Duration::from_secs(30);
    params.not_after = params.not_before + Duration::from_secs(3600);
    params
        .key_usages
        .push(rcgen::KeyUsagePurpose::DigitalSignature);
    params.extended_key_usages.push(eku);
    let key = rcgen::KeyPair::generate().expect("leaf key");
    (params.signed_by(&key, ca, ca_key).expect("signed"), key)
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
    replicated_browser_routes(RouteBuilder::new(state))
        .into_router()
        .layer(Extension(
            PlatformIssuer::new(ISSUER.to_owned()).expect("fixture issuer"),
        ))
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
    fallback_request(
        &[(RESERVED_HEADER, RESERVED_TOKEN)],
        current_query(subject).to_string(),
    )
}

fn fallback_request(credentials: &[(&str, &str)], body: String) -> Request<Body> {
    let mut request = request(RESERVED_PATH, credentials, body);
    // The test starts at the listener's verified-peer extension.
    request
        .extensions_mut()
        .insert(PeerClientCertificate { der: Vec::new() });
    request
}

fn checkpoint_request(challenge: Uuid) -> Request<Body> {
    request(
        "/iam/internal/auth/session-liveness/checkpoint",
        &[("x-iam-checkpoint-token", CHECKPOINT_TOKEN)],
        json!({"challenge": challenge}).to_string(),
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
async fn reserved_concurrency_is_shared_and_checkpoint_writes_are_independent() {
    let [first, second, refused, checkpoint, recovery] = std::array::from_fn(|_| Uuid::new_v4());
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
    assert_eq!(
        status(fixture.router.clone(), checkpoint_request(checkpoint)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(fixture.reserved.entries(), [first, second]);

    fixture.reserved.release.add_permits(2);
    assert_eq!(pending_a.await.unwrap(), StatusCode::OK);
    assert_eq!(pending_b.await.unwrap(), StatusCode::OK);
    assert_eq!(reserved_status(worker_b, recovery).await, StatusCode::OK);
    assert_eq!(fixture.reserved.entries(), [first, second, recovery]);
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
        let denied = fallback_request(credentials, valid_query.clone());
        assert_eq!(
            status(fixture.router.clone(), denied).await,
            StatusCode::FORBIDDEN
        );
    }
    let malformed_unauthenticated = fallback_request(&[], "{".to_owned());
    assert_eq!(
        status(fixture.router.clone(), malformed_unauthenticated).await,
        StatusCode::FORBIDDEN
    );
    for invalid_body in [
        "{".to_owned(),
        json!({"digest": "ab".repeat(31)}).to_string(),
        json!({"digest": "AB".repeat(32)}).to_string(),
        json!({"digest": "ab".repeat(32), "issuer": "https://organization.example/iam"})
            .to_string(),
        json!({"digest": "ab".repeat(32), "confirming_logout": null}).to_string(),
        format!("{}{}", " ".repeat(256), valid_query),
    ] {
        let denied = fallback_request(&valid_credential, invalid_body);
        assert_eq!(
            status(fixture.router.clone(), denied).await,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(fixture.reserved.entry_count(), 0);
    assert_eq!(
        reserved_status(fixture.router.clone(), subject).await,
        StatusCode::OK
    );
    assert_eq!(fixture.reserved.entries(), [subject]);
}

#[tokio::test]
async fn reserved_path_is_exact() {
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
        "/iam/internal/auth/browser-session/fallback/",
        &credential,
        current_query(subject).to_string(),
    );
    assert_eq!(
        status(fixture.router.clone(), alternate_path).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(fixture.reserved.entry_count(), 0);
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
    let [first, refused, checkpoint] = std::array::from_fn(|_| Uuid::new_v4());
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
    assert_eq!(
        status(fixture.router, checkpoint_request(checkpoint)).await,
        StatusCode::NO_CONTENT
    );
}
