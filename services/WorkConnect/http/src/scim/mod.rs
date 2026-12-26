//! Private, workload-only SCIM routes. A validated secret selects the full binding.
mod wire;

use axum::{
    body::to_bytes,
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rustycog::command::{CommandContext, GenericCommandService};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use work_connect_application::command::ScimCommand;
use work_connect_domain::{
    digest, is_digest,
    provisioning::{
        scim::{Edit, Kind, Problem, Reply, Request as Operation, Write},
        Binding, DirectoryRevision,
    },
};

const CONTENT: &str = "application/scim+json";
const PREFIX: &str = "/work-connect/scim/v2";
const SCIM_RATE_WINDOW: Duration = Duration::from_secs(60);
const SCIM_MAX_REQUESTS_PER_WINDOW: u32 = 120;
const SCIM_MAX_AUTH_FAILURES_PER_WINDOW: u32 = 30;

/// Runtime binding with a digest of a dedicated random workload secret
/// and an optional overlap previous secret for zero-downtime dual-token rotation.
pub struct Registration {
    binding: Binding,
    verifier: String,
    previous_verifier: Option<String>,
}

impl Registration {
    /// Accept only canonical encodings of a 256-bit credential.
    #[must_use]
    pub fn new(binding: Binding, token: &str) -> Option<Self> {
        is_digest(token).then(|| Self {
            binding,
            verifier: digest(token),
            previous_verifier: None,
        })
    }

    /// Attach an overlap previous 256-bit token during dual-token rotation.
    #[must_use]
    pub fn with_previous_token(mut self, previous: &str) -> Option<Self> {
        if !is_digest(previous) {
            return None;
        }
        let prev_digest = digest(previous);
        if bool::from(prev_digest.as_bytes().ct_eq(self.verifier.as_bytes())) {
            return None;
        }
        self.previous_verifier = Some(prev_digest);
        Some(self)
    }

    fn matches(&self, candidate_verifier: &str) -> bool {
        let primary = bool::from(
            self.verifier
                .as_bytes()
                .ct_eq(candidate_verifier.as_bytes()),
        );
        let secondary = self
            .previous_verifier
            .as_deref()
            .is_some_and(|prev| bool::from(prev.as_bytes().ct_eq(candidate_verifier.as_bytes())));
        primary || secondary
    }
}

struct RateCounter {
    window_start: Instant,
    count: u32,
}

impl RateCounter {
    fn hit(&mut self, now: Instant, limit: u32) -> bool {
        if now.duration_since(self.window_start) >= SCIM_RATE_WINDOW {
            self.window_start = now;
            self.count = 0;
        }
        if self.count >= limit {
            return false;
        }
        self.count += 1;
        true
    }
}

struct RateLimiter {
    by_binding: HashMap<Uuid, RateCounter>,
    auth_failures_by_source: HashMap<String, RateCounter>,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            by_binding: HashMap::new(),
            auth_failures_by_source: HashMap::new(),
        }
    }

    fn record_auth_failure(&mut self, source_key: &str) -> bool {
        let now = Instant::now();
        if !self.auth_failures_by_source.contains_key(source_key)
            && self.auth_failures_by_source.len() >= 256
        {
            self.auth_failures_by_source
                .retain(|_, c| now.duration_since(c.window_start) < SCIM_RATE_WINDOW);
            // Fail closed when all 256 active failure buckets are occupied so an
            // attacker cannot evict legitimately throttled sources by rotating keys.
            if self.auth_failures_by_source.len() >= 256 {
                return false;
            }
        }
        self.auth_failures_by_source
            .entry(source_key.to_owned())
            .or_insert(RateCounter {
                window_start: now,
                count: 0,
            })
            .hit(now, SCIM_MAX_AUTH_FAILURES_PER_WINDOW)
    }

    fn allow_binding(&mut self, binding_id: Uuid) -> bool {
        let now = Instant::now();
        if self.by_binding.len() > 256 {
            self.by_binding
                .retain(|_, c| now.duration_since(c.window_start) < SCIM_RATE_WINDOW);
        }
        self.by_binding
            .entry(binding_id)
            .or_insert(RateCounter {
                window_start: now,
                count: 0,
            })
            .hit(now, SCIM_MAX_REQUESTS_PER_WINDOW)
    }
}

fn normalize_peer_ip(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => format!("ip:{v4}"),
        std::net::IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            format!("ip6:{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

/// Attribute auth failures strictly to the verified transport socket peer IP
/// (never spoofable `X-Forwarded-For` or caller-controlled `Authorization`
/// prefixes). Requests without socket metadata share one single `"unattributed"`
/// bucket so rotating headers cannot bypass the failure budget.
fn failure_source_key(request: &Request) -> String {
    if let Some(peer) = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
    {
        return normalize_peer_ip(peer.0.ip());
    }
    "unattributed".to_owned()
}

struct Service {
    commands: Arc<GenericCommandService>,
    origin: String,
    registrations: Vec<Registration>,
    limiter: Mutex<RateLimiter>,
}

/// Build only the private provisioning routes for the configured sources.
pub fn router(
    commands: Arc<GenericCommandService>,
    origin: String,
    registrations: Vec<Registration>,
) -> Router {
    if registrations.is_empty() {
        return Router::new();
    }
    Router::new()
        .route("/scim/v2/{collection}", post(create))
        .route(
            "/scim/v2/{collection}/{id}",
            get(item).put(item).patch(item).delete(item),
        )
        .layer(middleware::from_fn(super::private_response))
        .with_state(Arc::new(Service {
            commands,
            origin,
            registrations,
            limiter: Mutex::new(RateLimiter::new()),
        }))
}

enum ScimRejection {
    Problem(Problem),
    Throttled,
}

impl ScimRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Problem(problem) => error(problem),
            Self::Throttled => too_many_requests(),
        }
    }
}

async fn create(
    State(service): State<Arc<Service>>,
    Path(collection): Path<String>,
    request: Request,
) -> Response {
    service
        .serve(&collection, None, request)
        .await
        .unwrap_or_else(ScimRejection::into_response)
}

async fn item(
    State(service): State<Arc<Service>>,
    Path((collection, id)): Path<(String, String)>,
    request: Request,
) -> Response {
    service
        .serve(&collection, Some(&id), request)
        .await
        .unwrap_or_else(ScimRejection::into_response)
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

impl Service {
    fn authorize(&self, request: &Request) -> Result<Binding, ScimRejection> {
        let headers = request.headers();
        if headers.contains_key(header::COOKIE) || headers.contains_key(header::ORIGIN) {
            return Err(self.reject_auth_failure(request));
        }
        let Some(token) = single(headers, "authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|v| is_digest(v))
        else {
            return Err(self.reject_auth_failure(request));
        };
        let verifier = digest(token);
        let mut selected = None;
        for registration in &self.registrations {
            if registration.matches(&verifier) {
                if selected.is_some() {
                    return Err(self.reject_auth_failure(request));
                }
                selected = Some(registration.binding);
            }
        }
        let Some(binding) = selected else {
            return Err(self.reject_auth_failure(request));
        };
        let allowed = self
            .limiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .allow_binding(binding.scope.organization);
        if !allowed {
            return Err(ScimRejection::Throttled);
        }
        Ok(binding)
    }

    fn reject_auth_failure(&self, request: &Request) -> ScimRejection {
        let source_key = failure_source_key(request);
        let within_budget = self
            .limiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_auth_failure(&source_key);
        if within_budget {
            ScimRejection::Problem(Problem::Denied)
        } else {
            ScimRejection::Throttled
        }
    }

    async fn serve(
        &self,
        collection: &str,
        id: Option<&str>,
        request: Request,
    ) -> Result<Response, ScimRejection> {
        let binding = self.authorize(&request)?;
        if request.uri().query().is_some() {
            return Err(ScimRejection::Problem(Problem::Invalid));
        }
        let kind = match collection {
            "Users" => Kind::User,
            "Groups" => Kind::Group,
            _ => return Err(ScimRejection::Problem(Problem::Missing)),
        };
        let operation = parse(binding, kind, id, request)
            .await
            .map_err(ScimRejection::Problem)?;
        let reply = self
            .commands
            .execute_once(ScimCommand::new(binding, operation), CommandContext::new())
            .await
            .map_err(|_| ScimRejection::Problem(Problem::Unavailable))?
            .map_err(ScimRejection::Problem)?;
        self.respond(binding, collection, reply)
            .map_err(ScimRejection::Problem)
    }

    fn respond(
        &self,
        binding: Binding,
        collection: &str,
        reply: Reply,
    ) -> Result<Response, Problem> {
        let Some(record) = reply.record else {
            return Ok(StatusCode::NO_CONTENT.into_response());
        };
        let status = if reply.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        let location = format!("{}{PREFIX}/{collection}/{}", self.origin, reply.id);
        let etag = version(binding, reply.id, reply.revision);
        let value = wire::resource(reply.id, record, &location, &etag);
        let mut response = (status, Json(value)).into_response();
        for (name, value) in [
            (header::LOCATION, location.as_str()),
            (header::ETAG, etag.as_str()),
            (header::CONTENT_TYPE, CONTENT),
        ] {
            response.headers_mut().insert(
                name,
                HeaderValue::from_str(value).map_err(|_| Problem::Unavailable)?,
            );
        }
        Ok(response)
    }
}

fn version(binding: Binding, id: Uuid, revision: DirectoryRevision) -> String {
    format!("W/\"{}-{id}-{}\"", binding.epoch.0, revision.0)
}

fn precondition(
    headers: &HeaderMap,
    binding: Binding,
    id: Uuid,
) -> Result<DirectoryRevision, Problem> {
    let etag = single(headers, "if-match").ok_or(Problem::Stale)?;
    let revision = etag
        .strip_suffix('"')
        .and_then(|s| s.rsplit_once('-'))
        .and_then(|(_, n)| n.parse().ok())
        .map(DirectoryRevision)
        .ok_or(Problem::Stale)?;
    if version(binding, id, revision) != etag {
        return Err(Problem::Stale);
    }
    Ok(revision)
}

async fn parse(
    binding: Binding,
    kind: Kind,
    id: Option<&str>,
    request: Request,
) -> Result<Operation, Problem> {
    let (parts, body) = request.into_parts();
    let id = id.map(wire::uuid).transpose()?;
    if parts.method == Method::GET {
        return Ok(Operation::Read(kind, id.ok_or(Problem::Invalid)?));
    }
    if parts.method != Method::DELETE
        && !single(&parts.headers, "content-type")
            .and_then(|v| v.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(CONTENT))
    {
        return Err(Problem::Invalid);
    }
    let operation = wire::uuid(single(&parts.headers, "idempotency-key").ok_or(Problem::Invalid)?)?;
    let bytes = to_bytes(body, 64 * 1024)
        .await
        .map_err(|_| Problem::Invalid)?;
    let change = if let Some(id) = id {
        let expected = precondition(&parts.headers, binding, id)?;
        let edit = match parts.method {
            Method::PUT => Edit::Replace(wire::record(kind, &bytes)?),
            Method::PATCH => Edit::Patch(wire::changes(&bytes)?),
            Method::DELETE if bytes.is_empty() => Edit::Delete,
            _ => return Err(Problem::Invalid),
        };
        Write::Modify {
            kind,
            id,
            expected,
            edit,
        }
    } else {
        if parts.headers.contains_key(header::IF_MATCH) {
            return Err(Problem::Invalid);
        }
        Write::Create(wire::record(kind, &bytes)?)
    };
    Ok(Operation::Write(operation, change))
}

fn too_many_requests() -> Response {
    let value = json!({"schemas":["urn:ietf:params:scim:api:messages:2.0:Error"],"status":"429"});
    let mut response = (StatusCode::TOO_MANY_REQUESTS, Json(value)).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT));
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    response
}

fn error(problem: Problem) -> Response {
    let status = match problem {
        Problem::Denied => StatusCode::UNAUTHORIZED,
        Problem::Missing => StatusCode::NOT_FOUND,
        Problem::Invalid => StatusCode::BAD_REQUEST,
        Problem::Conflict => StatusCode::CONFLICT,
        Problem::Stale => StatusCode::PRECONDITION_FAILED,
        Problem::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let value =
        json!({"schemas":["urn:ietf:params:scim:api:messages:2.0:Error"],"status":status.as_str()});
    let mut response = (status, Json(value)).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT));
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

#[cfg(test)]
mod rotation_and_rate_limit_tests {
    use super::{
        too_many_requests, RateLimiter, Registration, SCIM_MAX_AUTH_FAILURES_PER_WINDOW,
        SCIM_MAX_REQUESTS_PER_WINDOW,
    };
    use axum::http::StatusCode;
    use uuid::Uuid;
    use work_connect_domain::{
        digest,
        provisioning::{Binding, ConfigRevision, Epoch, Scope, SourceKind},
    };

    fn sample_binding() -> Binding {
        Binding {
            scope: Scope {
                organization: Uuid::new_v4(),
                population: Uuid::new_v4(),
                source: Uuid::new_v4(),
            },
            kind: SourceKind::Scim,
            fingerprint: [1; 32],
            epoch: Epoch(1),
            config: ConfigRevision(1),
            enabled: true,
        }
    }

    #[test]
    fn dual_token_registration_accepts_primary_and_previous_and_rejects_duplicate() {
        let primary = digest("primary-scim-secret");
        let previous = digest("previous-scim-secret");
        let other = digest("other-scim-secret");
        let reg = Registration::new(sample_binding(), &primary)
            .expect("primary")
            .with_previous_token(&previous)
            .expect("previous");
        assert!(reg.matches(&digest(&primary)));
        assert!(reg.matches(&digest(&previous)));
        assert!(!reg.matches(&digest(&other)));
        assert!(Registration::new(sample_binding(), &primary)
            .expect("primary")
            .with_previous_token(&primary)
            .is_none());
        assert!(Registration::new(sample_binding(), &primary)
            .expect("primary")
            .with_previous_token("not-a-valid-256-bit-token")
            .is_none());
    }

    #[test]
    fn rate_limiter_bounds_auth_failures_and_per_binding_requests() {
        let mut limiter = RateLimiter::new();
        let org = Uuid::new_v4();
        for _ in 0..SCIM_MAX_REQUESTS_PER_WINDOW {
            assert!(limiter.allow_binding(org));
        }
        assert!(!limiter.allow_binding(org));

        for _ in 0..SCIM_MAX_AUTH_FAILURES_PER_WINDOW {
            assert!(limiter.record_auth_failure("attacker-a"));
        }
        assert!(!limiter.record_auth_failure("attacker-a"));
        assert!(limiter.record_auth_failure("attacker-b"));
        assert_eq!(too_many_requests().status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn scim_router_enforces_dual_token_rotation_headers_and_rate_limits() {
        use axum::http::header::{AUTHORIZATION, COOKIE, ORIGIN, RETRY_AFTER};
        use rustycog::command::{CommandRegistry, GenericCommandService};
        use std::sync::Arc;

        let primary = digest("router-primary-scim-secret");
        let previous = digest("router-previous-scim-secret");
        let binding = sample_binding();
        let reg = Registration::new(binding, &primary)
            .expect("primary")
            .with_previous_token(&previous)
            .expect("previous");
        let commands = Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new())));
        let server = axum_test::TestServer::new(super::router(
            commands,
            "https://work-connect.example".into(),
            vec![reg],
        ))
        .expect("test server");

        let with_cookie = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {primary}"))
            .add_header(COOKIE, "session=bad")
            .await;
        assert_eq!(with_cookie.status_code(), StatusCode::UNAUTHORIZED);

        let with_origin = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {primary}"))
            .add_header(ORIGIN, "https://evil.example")
            .await;
        assert_eq!(with_origin.status_code(), StatusCode::UNAUTHORIZED);

        let with_query = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111?filter=bad")
            .add_header(AUTHORIZATION, format!("Bearer {previous}"))
            .await;
        assert_eq!(with_query.status_code(), StatusCode::BAD_REQUEST);

        let bad_collection = server
            .post("/scim/v2/Roles")
            .add_header(AUTHORIZATION, format!("Bearer {primary}"))
            .await;
        assert_eq!(bad_collection.status_code(), StatusCode::NOT_FOUND);

        let valid_user_read = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {previous}"))
            .await;
        assert_eq!(
            valid_user_read.status_code(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        // Two prior auth rejections (with_cookie, with_origin) already charged the
        // same unattributed source bucket; rotating bearer prefixes cannot bypass it.
        let unknown = digest("router-unknown-scim-secret");
        for i in 0..(SCIM_MAX_AUTH_FAILURES_PER_WINDOW - 2) {
            let rotated = digest(&format!("router-unknown-scim-secret-{i}"));
            let denied = server
                .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
                .add_header(AUTHORIZATION, format!("Bearer {rotated}"))
                .await;
            assert_eq!(denied.status_code(), StatusCode::UNAUTHORIZED);
        }
        // The offending invalid caller is throttled, while a valid tenant IdP
        // token is never blocked by cross-tenant auth-failure noise.
        let attacker_throttled = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {unknown}"))
            .await;
        assert_eq!(
            attacker_throttled.status_code(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(attacker_throttled.header(RETRY_AFTER), "60");

        let valid_still_admitted = server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {primary}"))
            .await;
        assert_eq!(
            valid_still_admitted.status_code(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn scim_router_rejects_ambiguous_tokens_and_throttles_binding_flood() {
        use axum::http::header::AUTHORIZATION;
        use rustycog::command::{CommandRegistry, GenericCommandService};
        use std::sync::Arc;

        let shared = digest("router-shared-scim-secret");
        let commands = Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new())));
        let dup_server = axum_test::TestServer::new(super::router(
            commands.clone(),
            "https://work-connect.example".into(),
            vec![
                Registration::new(sample_binding(), &shared).expect("r1"),
                Registration::new(sample_binding(), &shared).expect("r2"),
            ],
        ))
        .expect("dup server");
        let ambig = dup_server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111")
            .add_header(AUTHORIZATION, format!("Bearer {shared}"))
            .await;
        assert_eq!(ambig.status_code(), StatusCode::UNAUTHORIZED);

        let flood_server = axum_test::TestServer::new(super::router(
            commands,
            "https://work-connect.example".into(),
            vec![Registration::new(sample_binding(), &shared).expect("r1")],
        ))
        .expect("flood server");
        for _ in 0..SCIM_MAX_REQUESTS_PER_WINDOW {
            let resp = flood_server
                .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111?x=1")
                .add_header(AUTHORIZATION, format!("Bearer {shared}"))
                .await;
            assert_eq!(resp.status_code(), StatusCode::BAD_REQUEST);
        }
        let limited = flood_server
            .get("/scim/v2/Users/11111111-1111-4111-8111-111111111111?x=1")
            .add_header(AUTHORIZATION, format!("Bearer {shared}"))
            .await;
        assert_eq!(limited.status_code(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn scim_rate_limiter_ignores_spoofed_xff_and_refuses_bucket_eviction() {
        use axum::http::Request;
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

        let mut req_a = Request::builder()
            .uri("/scim/v2/Users")
            .header("x-forwarded-for", "1.1.1.1")
            .body(axum::body::Body::empty())
            .ok();
        let mut req_b = Request::builder()
            .uri("/scim/v2/Users")
            .header("x-forwarded-for", "2.2.2.2")
            .body(axum::body::Body::empty())
            .ok();
        if let (Some(a), Some(b)) = (req_a.as_mut(), req_b.as_mut()) {
            assert_eq!(super::failure_source_key(a), "unattributed");
            assert_eq!(super::failure_source_key(b), "unattributed");
            a.extensions_mut()
                .insert(axum::extract::ConnectInfo(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
                    443,
                )));
            assert_eq!(super::failure_source_key(a), "ip:10.0.0.5");
            b.extensions_mut()
                .insert(axum::extract::ConnectInfo(SocketAddr::new(
                    IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 3, 4, 5, 6)),
                    443,
                )));
            assert_eq!(super::failure_source_key(b), "ip6:2001:db8:1:2::/64");
        }

        let mut limiter = super::RateLimiter::new();
        for _ in 0..SCIM_MAX_AUTH_FAILURES_PER_WINDOW {
            assert!(limiter.record_auth_failure("ip:10.0.0.9"));
        }
        assert!(!limiter.record_auth_failure("ip:10.0.0.9"));
        for i in 0..260 {
            let _ = limiter.record_auth_failure(&format!("ip:10.1.0.{i}"));
        }
        // Existing throttled source must NOT be evicted by 260 distinct overflow keys.
        assert!(!limiter.record_auth_failure("ip:10.0.0.9"));
        assert!(!limiter.record_auth_failure("ip:10.2.0.1"));
    }
}
