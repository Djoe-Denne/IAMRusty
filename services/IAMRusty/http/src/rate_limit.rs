//! Shared authentication admission and local work permits for IAM.

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Request},
    http::{header, Extensions, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use iam_configuration::security::{AuthRateLimitConfig, SecurityMode};
use rate_admission::{Admission, Refusal, Service, SourcePolicy};
use rustycog::http::PeerClientCertificate;
use sha2::Sha256;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAX_AUTH_BODY: usize = 16 * 1024;
const MAX_XFF_BYTES: usize = 1024;
const MAX_XFF_HOPS: usize = 8;

struct ExpectedInternalToken {
    len: usize,
    sha256: [u8; 32],
}

struct InternalTokenState {
    token: Option<ExpectedInternalToken>,
    locked: bool,
}

static INTERNAL_TOKEN: RwLock<InternalTokenState> = RwLock::new(InternalTokenState {
    token: None,
    locked: false,
});

/// Normalize a peer address for local rate-limit bucketing: IPv4 stays exact
/// (including IPv4-mapped IPv6), while IPv6 collapses to its `/64` prefix so a
/// single residential allocation cannot exhaust per-IP bucket capacity.
#[must_use]
pub(crate) const fn normalize_source_ip(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let [a, b, c, d, _, _, _, _] = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

/// Configure the shared secret required by internal `IdP` token routes.
///
/// # Errors
/// Returns an error if a different secret was already installed in this process.
pub fn configure_internal_service_token(token: impl Into<String>) -> Result<(), &'static str> {
    configure_internal_service_token_with_mode(token, false)
}

/// Configure the internal service token with explicit overwrite policy.
///
/// Production and local modes set `allow_overwrite = false` (immutable once set,
/// idempotent for the exact same secret). Only `SecurityMode::IsolatedTest` sets
/// `allow_overwrite = true` so multi-app test binaries can install distinct tokens
/// without weakening non-test fail-closed immutability.
///
/// # Errors
/// Returns an error if the token lock is poisoned or if a locked token conflicts.
pub fn configure_internal_service_token_with_mode(
    token: impl Into<String>,
    allow_overwrite: bool,
) -> Result<(), &'static str> {
    use sha2::Digest as _;
    use subtle::ConstantTimeEq as _;

    let token = token.into();
    let sha256: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    let candidate = ExpectedInternalToken {
        len: token.len(),
        sha256,
    };
    let mut state = INTERNAL_TOKEN
        .write()
        .map_err(|_| "Internal service token state unavailable")?;
    let outcome = if let Some(existing) = &state.token {
        let same = existing.sha256.ct_eq(&candidate.sha256) & existing.len.ct_eq(&candidate.len);
        if bool::from(same) {
            if !allow_overwrite {
                state.locked = true;
            }
            Ok(())
        } else if state.locked || !allow_overwrite {
            Err("Internal service token already configured differently")
        } else {
            state.token = Some(candidate);
            Ok(())
        }
    } else {
        state.token = Some(candidate);
        if !allow_overwrite {
            state.locked = true;
        }
        Ok(())
    };
    drop(state);
    outcome
}

/// Required header value for `/internal/{provider}/token` and `/revoke`.
///
/// # Errors
///
/// Returns [`StatusCode::FORBIDDEN`] when the shared secret is unset or the header does not match.
pub fn require_internal_service_token(headers: &HeaderMap) -> Result<(), StatusCode> {
    use sha2::Digest as _;
    use subtle::ConstantTimeEq as _;

    let state = INTERNAL_TOKEN.read().map_err(|_| StatusCode::FORBIDDEN)?;
    let Some(expected) = state.token.as_ref() else {
        return Err(StatusCode::FORBIDDEN);
    };
    if expected.len == 0 {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut values = headers.get_all("x-iam-internal-token").iter();
    let Some(first) = values.next() else {
        return Err(StatusCode::FORBIDDEN);
    };
    if values.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let presented = first.as_bytes();
    let presented_digest: [u8; 32] = Sha256::digest(presented).into();
    let digest_match = presented_digest.ct_eq(&expected.sha256);
    let len_match = presented.len().ct_eq(&expected.len);
    drop(state);
    if bool::from(digest_match & len_match) {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// Compare two secret token buffers in constant time without leaking length
/// boundaries via data-dependent loop iterations or branches.
pub(crate) fn constant_time_token_eq(left: &[u8], right: &[u8]) -> bool {
    use sha2::Digest as _;
    use subtle::ConstantTimeEq as _;

    let left_digest = Sha256::digest(left);
    let right_digest = Sha256::digest(right);
    let digest_match = left_digest.ct_eq(&right_digest);
    let len_match = left.len().ct_eq(&right.len());
    bool::from(digest_match & len_match)
}

pub(crate) fn is_protected_limit(path: &str) -> bool {
    let path = path.strip_prefix("/iam").unwrap_or(path);
    matches!(
        path,
        "/api/auth/password/reset-authenticated"
            | crate::handlers::totp::ENROLLMENT
            | crate::handlers::totp::CONFIRM
    ) || path
        .strip_prefix("/api/me/totp/enrollment/")
        .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains('/'))
}

fn is_limited_path(path: &str) -> bool {
    if is_protected_limit(path) {
        return true;
    }
    let path = path.strip_prefix("/iam").unwrap_or(path);
    matches!(
        path,
        "/api/auth/verify"
            | "/api/auth/resend-verification"
            | "/api/auth/password/reset-request"
            | "/api/auth/password/reset-confirm"
            | "/api/auth/password/reset-validate"
            | "/api/auth/username/check"
    ) || path
        .strip_prefix("/api/auth/")
        .and_then(|suffix| suffix.split_once('/'))
        .is_some_and(|(_, action)| {
            matches!(action, "callback" | "signup-callback" | "test-callback")
        })
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum BucketKey {
    Source(IpAddr),
    Account([u8; 32]),
}

/// Per-router permits and a shared, mandatory Redis budget outside isolated tests.
pub struct AuthRateLimiter {
    config: AuthRateLimitConfig,
    shared: Option<Admission>,
    source_buckets: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    account_buckets: Mutex<HashMap<[u8; 32], (Instant, u32)>>,
    concurrency: Arc<Semaphore>,
    account_key: [u8; 32],
    mesh_gateway_san: String,
}

impl AuthRateLimiter {
    /// Construct at boot; excessive bounds and implicit exemptions are refused.
    ///
    /// # Errors
    /// Rejects invalid budgets, untrusted proxy policy, missing admission material
    /// and attempts to disable protection outside explicit isolated tests.
    pub fn new(config: AuthRateLimitConfig, mode: SecurityMode) -> Result<Self, &'static str> {
        Self::with_shared(config, mode, || Admission::from_env(Service::Iam))
    }

    fn with_shared(
        config: AuthRateLimitConfig,
        mode: SecurityMode,
        load: impl FnOnce() -> Result<Admission, &'static str>,
    ) -> Result<Self, &'static str> {
        if config.source_limit == 0
            || config.subnet_limit == Some(0)
            || config.account_limit == 0
            || config.browser_challenge_limit == 0
            || config.browser_challenge_subnet_limit == Some(0)
            || !(1..=3600).contains(&config.window_seconds)
            || !(2..=100_000).contains(&config.max_buckets)
            || !(1..=256).contains(&config.max_concurrent)
            || config.trusted_proxies.len() > 32
            || config.trusted_proxies.iter().any(|proxy| !proxy.is_valid())
            || (config.disabled && mode != SecurityMode::IsolatedTest)
        {
            return Err("invalid IAM rate-limit policy");
        }
        let shared = if mode == SecurityMode::IsolatedTest {
            None
        } else {
            let admission = load()?;
            if admission.service() != Service::Iam {
                return Err("wrong admission service for IAM");
            }
            Some(admission)
        };
        let mut account_key = [0; 32];
        account_key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        account_key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        Ok(Self {
            concurrency: Arc::new(Semaphore::new(config.max_concurrent)),
            config,
            shared,
            source_buckets: Mutex::new(HashMap::new()),
            account_buckets: Mutex::new(HashMap::new()),
            account_key,
            mesh_gateway_san: String::new(),
        })
    }

    /// Reuse the configured mTLS gateway identity when no IP-pinned list is set.
    #[must_use]
    pub fn with_mesh_gateway_san(mut self, san: &str) -> Self {
        san.trim().clone_into(&mut self.mesh_gateway_san);
        self
    }

    pub(crate) const fn has_shared_admission(&self) -> bool {
        self.shared.is_some()
    }

    #[cfg(test)]
    pub(crate) fn with_shared_for_test(config: AuthRateLimitConfig, admission: Admission) -> Self {
        Self::with_shared(config, SecurityMode::Verified, || Ok(admission))
            .expect("valid test rate-limit config")
    }

    pub(crate) const fn browser_challenge_limit(&self) -> u32 {
        self.config.browser_challenge_limit
    }

    pub(crate) const fn window(&self) -> Duration {
        Duration::from_secs(self.config.window_seconds)
    }

    fn take_slot(&self, key: BucketKey, limit: u32, now: Instant) -> bool {
        let window = Duration::from_secs(self.config.window_seconds);
        match key {
            BucketKey::Source(ip) => Self::take_bucket_slot(
                &self.source_buckets,
                normalize_source_ip(ip),
                limit,
                window,
                self.config.max_buckets,
                now,
            ),
            BucketKey::Account(digest) => Self::take_bucket_slot(
                &self.account_buckets,
                digest,
                limit,
                window,
                self.config.max_buckets,
                now,
            ),
        }
    }

    fn take_bucket_slot<K: Eq + std::hash::Hash>(
        buckets: &Mutex<HashMap<K, (Instant, u32)>>,
        key: K,
        limit: u32,
        window: Duration,
        max_buckets: usize,
        now: Instant,
    ) -> bool {
        let mut store = buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((start, count)) = store.get_mut(&key) {
            if now.saturating_duration_since(*start) >= window {
                *start = now;
                *count = 1;
                return limit > 0;
            }
            let admitted = *count < limit;
            if admitted {
                *count += 1;
            }
            return admitted;
        }
        if store.len() >= max_buckets {
            // Evict only expired buckets when at capacity: random sources cannot evict a live budget.
            store.retain(|_, (start, _)| now.saturating_duration_since(*start) < window);
            if store.len() >= max_buckets {
                return false;
            }
        }
        store.insert(key, (now, 1));
        drop(store);
        limit > 0
    }

    fn account_digest(&self, body: &[u8]) -> Option<[u8; 32]> {
        let value: serde_json::Value = serde_json::from_slice(body).ok()?;
        let (namespace, account) =
            if let Some(email) = value.get("email").and_then(serde_json::Value::as_str) {
                ("email:", email)
            } else {
                ("username:", value.get("username")?.as_str()?)
            };
        self.digest_identifier(namespace, account)
    }

    fn query_account_digest(&self, query: &str) -> Option<[u8; 32]> {
        url::form_urlencoded::parse(query.as_bytes()).find_map(|(name, value)| {
            match name.as_ref() {
                "email" => self.digest_identifier("email:", &value),
                "username" => self.digest_identifier("username:", &value),
                _ => None,
            }
        })
    }

    fn digest_identifier(&self, namespace: &str, account: &str) -> Option<[u8; 32]> {
        if account.len() > 320 || account.trim().is_empty() {
            return None;
        }
        let normalized = account.trim().to_lowercase();
        if let Some(shared) = &self.shared {
            return Some(shared.account_digest(namespace, &normalized));
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.account_key).ok()?;
        mac.update(namespace.as_bytes());
        mac.update(normalized.as_bytes());
        Some(mac.finalize().into_bytes().into())
    }

    /// Only the platform extractor supplies this verified authority.
    pub(crate) async fn take_authenticated_account(
        &self,
        issuer: &str,
        user_id: uuid::Uuid,
    ) -> Result<(), StatusCode> {
        if self.config.disabled {
            return Ok(());
        }
        if let Some(shared) = &self.shared {
            return shared
                .account(
                    issuer,
                    user_id,
                    self.config.account_limit,
                    self.config.window_seconds,
                )
                .await
                .map_err(refusal_status);
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.account_key)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        mac.update(b"subject:");
        mac.update(issuer.as_bytes());
        mac.update(user_id.as_bytes());
        self.admit_account_digest(Some(mac.finalize().into_bytes().into()))
    }

    pub(crate) fn source(&self, request: &Request) -> Result<IpAddr, StatusCode> {
        self.source_from(request.extensions(), request.headers())
    }

    pub(crate) fn source_from(
        &self,
        extensions: &Extensions,
        headers: &HeaderMap,
    ) -> Result<IpAddr, StatusCode> {
        let peer = extensions
            .get::<ConnectInfo<SocketAddr>>()
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
            .0
            .ip();
        let certificate = extensions.get::<PeerClientCertificate>();
        if let Some(proxy) = self
            .config
            .trusted_proxies
            .iter()
            .find(|proxy| proxy.matches_peer(peer))
        {
            if !certificate.is_some_and(|cert| peer_has_san(&cert.der, &proxy.dns_san)) {
                return Err(StatusCode::FORBIDDEN);
            }
            return forwarded_source(headers);
        }
        if self.config.trusted_proxies.is_empty()
            && !self.mesh_gateway_san.is_empty()
            && certificate.is_some_and(|cert| peer_has_san(&cert.der, &self.mesh_gateway_san))
        {
            return forwarded_source(headers);
        }
        // Even a syntactically valid XFF from an ordinary client is untrusted.
        Ok(peer)
    }

    fn reserve_work(&self) -> Result<OwnedSemaphorePermit, StatusCode> {
        self.concurrency
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)
    }

    fn source_policy(&self, source_limit: u32, subnet: Option<u32>) -> SourcePolicy {
        SourcePolicy {
            source_limit,
            subnet_limit: subnet.unwrap_or_else(|| source_limit.saturating_mul(10)),
            account_limit: self.config.account_limit,
            window_seconds: self.config.window_seconds,
        }
    }

    pub(crate) async fn admit_anonymous_challenge(&self, peer: IpAddr) -> Result<(), StatusCode> {
        if let Some(shared) = &self.shared {
            let policy = self.source_policy(
                self.config.browser_challenge_limit,
                self.config.browser_challenge_subnet_limit,
            );
            shared
                .anonymous_challenge(peer, policy)
                .await
                .map_err(refusal_status)?;
        }
        Ok(())
    }

    pub(crate) async fn admit_session_challenge(
        &self,
        digest: &[u8; 32],
    ) -> Result<(), StatusCode> {
        if let Some(shared) = &self.shared {
            shared
                .session_challenge(digest)
                .await
                .map_err(refusal_status)?;
        }
        Ok(())
    }

    async fn admit_anonymous(
        &self,
        source: IpAddr,
        account: Option<[u8; 32]>,
    ) -> Result<(), StatusCode> {
        if let Some(shared) = &self.shared {
            let policy = self.source_policy(self.config.source_limit, self.config.subnet_limit);
            return shared
                .anonymous(source, policy, account)
                .await
                .map_err(refusal_status);
        }
        if !self.take_slot(
            BucketKey::Source(source.to_canonical()),
            self.config.source_limit,
            Instant::now(),
        ) {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        self.admit_account_digest(account)
    }

    fn admit_account_digest(&self, account: Option<[u8; 32]>) -> Result<(), StatusCode> {
        if account.is_some_and(|digest| {
            !self.take_slot(
                BucketKey::Account(digest),
                self.config.account_limit,
                Instant::now(),
            )
        }) {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        Ok(())
    }

    pub(crate) async fn admit_browser_password(
        &self,
        source: IpAddr,
        email: &str,
    ) -> Result<Option<OwnedSemaphorePermit>, StatusCode> {
        if self.config.disabled {
            return Ok(None);
        }
        let permit = self.reserve_work()?;
        self.admit_anonymous(source, self.digest_identifier("email:", email))
            .await?;
        Ok(Some(permit))
    }
}

const fn refusal_status(refusal: Refusal) -> StatusCode {
    match refusal {
        Refusal::Exhausted(_) => StatusCode::TOO_MANY_REQUESTS,
        Refusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    }
}

pub(crate) fn peer_has_san(der: &[u8], expected: &str) -> bool {
    if der.len() > 16 * 1024 {
        return false;
    }
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    let Ok(Some(san)) = cert.subject_alternative_name() else {
        return false;
    };
    san.value.general_names.iter().any(|name| {
        matches!(name,
        x509_parser::extensions::GeneralName::DNSName(dns) if dns.eq_ignore_ascii_case(expected))
    })
}

fn forwarded_source(headers: &HeaderMap) -> Result<IpAddr, StatusCode> {
    let mut values = headers.get_all("x-forwarded-for").iter();
    let raw = values.next().ok_or(StatusCode::BAD_REQUEST)?;
    if values.next().is_some() || raw.as_bytes().len() > MAX_XFF_BYTES {
        return Err(StatusCode::BAD_REQUEST);
    }
    let raw = raw.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut source = None;
    for (index, hop) in raw.split(',').enumerate() {
        if index >= MAX_XFF_HOPS {
            return Err(StatusCode::BAD_REQUEST);
        }
        source = Some(hop.trim().parse().map_err(|_| StatusCode::BAD_REQUEST)?);
    }
    // Rightmost is the real peer appended by the trusted proxy, not the leftmost caller claim.
    source.ok_or(StatusCode::BAD_REQUEST)
}

/// Hold a local permit across handler work. Only anonymous operations need a peer.
/// Protected mutations charge the authenticated account in `PlatformUser`.
pub async fn rate_limit_auth(request: Request, next: Next) -> Response {
    if !is_limited_path(request.uri().path()) {
        return next.run(request).await;
    }
    let Some(limiter) = request.extensions().get::<Arc<AuthRateLimiter>>().cloned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response();
    };
    if limiter.config.disabled {
        return next.run(request).await;
    }
    let mut response = limited_request(&limiter, request, next)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    if matches!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
    ) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        response.headers_mut().insert(
            header::RETRY_AFTER,
            HeaderValue::from(limiter.config.window_seconds.min(60)),
        );
    }
    response
}

async fn limited_request(
    limiter: &AuthRateLimiter,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let source = if is_protected_limit(request.uri().path()) {
        None
    } else {
        Some(limiter.source(&request)?)
    };
    let _permit = limiter.reserve_work()?;
    let (parts, body) = request.into_parts();
    let bytes = tokio::time::timeout(Duration::from_secs(5), to_bytes(body, MAX_AUTH_BODY))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    if parts.uri.query().is_some_and(|query| query.len() > 4096) {
        return Err(StatusCode::URI_TOO_LONG);
    }
    if let Some(source) = source {
        let account = if parts.method == axum::http::Method::GET
            || parts.method == axum::http::Method::HEAD
        {
            parts
                .uri
                .query()
                .and_then(|query| limiter.query_account_digest(query))
        } else {
            limiter.account_digest(&bytes)
        };
        limiter.admit_anonymous(source, account).await?;
    }
    Ok(next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await)
}

#[cfg(test)]
mod shared_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn verified(config: AuthRateLimitConfig) -> Result<AuthRateLimiter, &'static str> {
        AuthRateLimiter::with_shared(config, SecurityMode::Verified, || {
            Ok(Admission::fixture(
                Service::Iam,
                rate_admission::OperationPolicy::default(),
            ))
        })
    }

    pub(super) fn limiter(max_buckets: usize) -> AuthRateLimiter {
        verified(AuthRateLimitConfig {
            source_limit: 2,
            account_limit: 2,
            max_buckets,
            ..AuthRateLimitConfig::default()
        })
        .unwrap()
    }

    fn request_from(peer: &str, forwarded: &str) -> Request {
        let mut request = Request::builder()
            .uri("/api/auth/password/reset-request")
            .header("x-forwarded-for", forwarded)
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        request
    }

    fn mesh_limiter() -> AuthRateLimiter {
        verified(AuthRateLimitConfig {
            source_limit: 2,
            trusted_proxies: vec![iam_configuration::security::TrustedAuthProxy {
                ip: "10.244.0.0".parse().unwrap(),
                prefix_len: Some(16),
                dns_san: "envoy-mesh".into(),
            }],
            ..AuthRateLimitConfig::default()
        })
        .unwrap()
    }

    fn mesh_request(forwarded: &str) -> Request {
        use rcgen::{CertificateParams, KeyPair};
        let mut request = request_from("10.244.2.19:3000", forwarded);
        let cert = CertificateParams::new(vec!["envoy-mesh".to_string()])
            .unwrap()
            .self_signed(&KeyPair::generate().unwrap())
            .unwrap();
        // Transport certificate verification happens before middleware; no network fixture.
        request.extensions_mut().insert(PeerClientCertificate {
            der: cert.der().to_vec(),
        });
        request
    }

    #[test]
    fn declared_mesh_proxy_clients_have_independent_source_quotas() {
        let limiter = mesh_limiter();
        let now = Instant::now();
        for client in ["192.0.2.1", "192.0.2.2"] {
            let request = mesh_request(client);
            let source = limiter.source(&request).unwrap();
            assert_eq!(source, client.parse::<IpAddr>().unwrap());
            for attempt in 0..3 {
                assert_eq!(
                    limiter.take_slot(BucketKey::Source(source), limiter.config.source_limit, now),
                    attempt < 2
                );
            }
        }
        assert_eq!(limiter.source_buckets.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn configured_mesh_identity_keeps_sources_separate_on_the_shared_connection() {
        let limiter = limiter(8).with_mesh_gateway_san("envoy-mesh");
        let first = limiter.source(&mesh_request("192.0.2.1")).unwrap();
        let second = limiter.source(&mesh_request("192.0.2.2")).unwrap();
        assert_ne!(first, second);
        for _ in 0..2 {
            assert!(limiter
                .admit_browser_password(first, "one@example.invalid")
                .await
                .is_ok());
        }
        assert!(limiter
            .admit_browser_password(first, "other@example.invalid")
            .await
            .is_err());
        assert!(limiter
            .admit_browser_password(second, "other@example.invalid")
            .await
            .is_ok());
        let without_peer = request_from("10.244.2.19:3000", "192.0.2.2");
        assert_eq!(
            limiter.source(&without_peer).unwrap(),
            "10.244.2.19".parse::<IpAddr>().unwrap()
        );
    }

    #[tokio::test]
    async fn recovery_and_browser_password_use_the_same_account_budget() {
        use axum::{middleware, routing::post, Extension, Router};
        use tower::ServiceExt as _;

        let limiter = Arc::new(limiter(16));
        let app = Router::new()
            .route(
                "/api/auth/password/reset-request",
                post(|| async { StatusCode::NO_CONTENT }),
            )
            .layer(middleware::from_fn(rate_limit_auth))
            .layer(Extension(limiter.clone()));
        let mut recovery = Request::post("/api/auth/password/reset-request")
            .body(Body::from(r#"{"email":"Owner@example.invalid"}"#))
            .unwrap();
        recovery
            .extensions_mut()
            .insert(ConnectInfo("192.0.2.1:8080".parse::<SocketAddr>().unwrap()));
        assert_eq!(
            app.oneshot(recovery).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        let browser = "192.0.2.2".parse().unwrap();
        assert!(limiter
            .admit_browser_password(browser, "owner@example.invalid")
            .await
            .is_ok());
        assert!(matches!(
            limiter
                .admit_browser_password(browser, "owner@example.invalid")
                .await,
            Err(StatusCode::TOO_MANY_REQUESTS)
        ));
    }

    #[test]
    fn declared_mesh_proxy_appended_peer_prevents_forged_xff_quota_bypass() {
        let limiter = mesh_limiter();
        let now = Instant::now();
        for (attempt, forged) in ["192.0.2.90", "192.0.2.91", "192.0.2.92"]
            .into_iter()
            .enumerate()
        {
            let request = mesh_request(&format!("{forged}, 192.0.2.1"));
            let source = limiter.source(&request).unwrap();
            assert_eq!(source, "192.0.2.1".parse::<IpAddr>().unwrap());
            assert_eq!(
                limiter.take_slot(BucketKey::Source(source), limiter.config.source_limit, now),
                attempt < 2
            );
        }
    }

    #[test]
    fn direct_peer_outside_declared_mesh_proxy_ignores_forged_xff() {
        let limiter = mesh_limiter();
        let now = Instant::now();
        for (attempt, forged) in ["192.0.2.1", "192.0.2.2", "invalid"]
            .into_iter()
            .enumerate()
        {
            let request = request_from("198.51.100.1:3000", forged);
            let source = limiter.source(&request).unwrap();
            assert_eq!(source, "198.51.100.1".parse::<IpAddr>().unwrap());
            assert_eq!(
                limiter.take_slot(BucketKey::Source(source), limiter.config.source_limit, now),
                attempt < 2
            );
        }
    }

    #[test]
    fn declared_mesh_proxy_still_requires_certificate_and_bounded_hops() {
        let limiter = mesh_limiter();
        let request = request_from("10.244.2.19:3000", "192.0.2.1");
        assert_eq!(limiter.source(&request), Err(StatusCode::FORBIDDEN));
        let at_bound = std::iter::repeat_n("192.0.2.1", MAX_XFF_HOPS)
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            limiter.source(&mesh_request(&at_bound)),
            Ok("192.0.2.1".parse().unwrap())
        );
        let over_bound = format!("{at_bound},192.0.2.1");
        assert_eq!(
            limiter.source(&mesh_request(&over_bound)),
            Err(StatusCode::BAD_REQUEST)
        );
        assert!(limiter.source_buckets.lock().unwrap().is_empty());
        assert!(limiter.account_buckets.lock().unwrap().is_empty());
    }

    #[test]
    fn invalid_proxy_network_is_rejected_at_limiter_boot() {
        let config = AuthRateLimitConfig {
            trusted_proxies: vec![iam_configuration::security::TrustedAuthProxy {
                ip: "0.0.0.0".parse().unwrap(),
                prefix_len: Some(0),
                dns_san: "envoy-mesh".into(),
            }],
            ..AuthRateLimitConfig::default()
        };
        assert!(verified(config).is_err());
    }

    #[test]
    fn spoofed_headers_do_not_change_untrusted_source_budget() {
        let limiter = limiter(8);
        let now = Instant::now();
        for (index, forwarded) in ["192.0.2.1", "192.0.2.2", "192.0.2.3"]
            .into_iter()
            .enumerate()
        {
            let request = request_from("198.51.100.1:3000", forwarded);
            let source = limiter.source(&request).unwrap();
            assert_eq!(source, "198.51.100.1".parse::<IpAddr>().unwrap());
            assert_eq!(
                limiter.take_slot(BucketKey::Source(source), 2, now),
                index < 2
            );
        }
    }

    #[test]
    fn duplicate_internal_service_token_header_is_rejected() {
        configure_internal_service_token("iam-handler-unit-token").expect("same token");
        let mut headers = HeaderMap::new();
        headers.append(
            "x-iam-internal-token",
            HeaderValue::from_static("iam-handler-unit-token"),
        );
        assert!(require_internal_service_token(&headers).is_ok());
        headers.append(
            "x-iam-internal-token",
            HeaderValue::from_static("iam-handler-unit-token"),
        );
        assert_eq!(
            require_internal_service_token(&headers),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn missing_peer_never_becomes_a_shared_local_bucket() {
        let request = Request::new(Body::empty());
        assert_eq!(
            limiter(8).source(&request),
            Err(StatusCode::SERVICE_UNAVAILABLE)
        );
    }

    #[test]
    fn trusted_ip_without_verified_tls_certificate_is_not_enough() {
        let mut config = AuthRateLimitConfig::default();
        config
            .trusted_proxies
            .push(iam_configuration::security::TrustedAuthProxy {
                ip: "198.51.100.1".parse().unwrap(),
                prefix_len: None,
                dns_san: "envoy-mesh".into(),
            });
        let limiter = verified(config).unwrap();
        let mut request = request_from("198.51.100.1:3000", "192.0.2.1");
        assert_eq!(limiter.source(&request), Err(StatusCode::FORBIDDEN));
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: vec![0; 10] });
        assert_eq!(limiter.source(&request), Err(StatusCode::FORBIDDEN));
    }

    #[test]
    fn only_allowlisted_proxy_tls_san_can_forward_client_source() {
        use rcgen::{CertificateParams, KeyPair};
        let config = AuthRateLimitConfig {
            trusted_proxies: vec![iam_configuration::security::TrustedAuthProxy {
                ip: "198.51.100.1".parse().unwrap(),
                prefix_len: None,
                dns_san: "envoy-mesh".into(),
            }],
            ..AuthRateLimitConfig::default()
        };
        let limiter = verified(config).unwrap();
        let mut request = request_from("198.51.100.1:3000", "192.0.2.99, 192.0.2.1");
        for (san, expected) in [
            ("other-client", Err(StatusCode::FORBIDDEN)),
            ("envoy-mesh", Ok("192.0.2.1".parse::<IpAddr>().unwrap())),
        ] {
            let cert = CertificateParams::new(vec![san.to_string()])
                .unwrap()
                .self_signed(&KeyPair::generate().unwrap())
                .unwrap();
            request.extensions_mut().insert(PeerClientCertificate {
                der: cert.der().to_vec(),
            });
            assert_eq!(limiter.source(&request), expected);
        }
    }

    #[test]
    fn trusted_forwarding_is_single_bounded_and_uses_appended_peer() {
        let request = request_from("198.51.100.1:3000", "192.0.2.99, 192.0.2.1");
        assert_eq!(
            forwarded_source(request.headers()).unwrap(),
            "192.0.2.1".parse::<IpAddr>().unwrap()
        );
        let mut headers = request.headers().clone();
        headers.append("x-forwarded-for", "192.0.2.100".parse().unwrap());
        assert_eq!(forwarded_source(&headers), Err(StatusCode::BAD_REQUEST));
        for raw in [
            "unknown".to_owned(),
            "1".repeat(MAX_XFF_BYTES + 1),
            std::iter::repeat_n("192.0.2.1", MAX_XFF_HOPS + 1)
                .collect::<Vec<_>>()
                .join(","),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert("x-forwarded-for", raw.parse().unwrap());
            assert_eq!(forwarded_source(&headers), Err(StatusCode::BAD_REQUEST));
        }
    }

    #[test]
    fn live_buckets_are_not_evicted_and_expiry_is_deterministic() {
        let limiter = limiter(2);
        let now = Instant::now();
        let a = "192.0.2.1".parse().unwrap();
        let b = "192.0.2.2".parse().unwrap();
        let c = "192.0.2.3".parse().unwrap();
        assert!(limiter.take_slot(BucketKey::Source(a), 1, now));
        assert!(limiter.take_slot(BucketKey::Source(b), 1, now));
        assert!(!limiter.take_slot(BucketKey::Source(c), 1, now));
        assert!(!limiter.take_slot(BucketKey::Source(a), 1, now));
        assert_eq!(limiter.source_buckets.lock().unwrap().len(), 2);
        assert!(limiter.take_slot(BucketKey::Source(c), 1, now + Duration::from_secs(60)));
        assert_eq!(limiter.source_buckets.lock().unwrap().len(), 1);
    }

    #[test]
    fn ipv6_slash64_coalesces_and_anonymous_source_flood_never_starves_accounts() {
        let limiter = limiter(2);
        let now = Instant::now();
        let v6_a: IpAddr = "2001:db8:abcd:1::1".parse().unwrap();
        let v6_b: IpAddr = "2001:db8:abcd:1::ffff".parse().unwrap();
        assert_eq!(normalize_source_ip(v6_a), normalize_source_ip(v6_b));
        assert!(limiter.take_slot(BucketKey::Source(v6_a), 2, now));
        assert!(limiter.take_slot(BucketKey::Source(v6_b), 2, now));
        assert!(!limiter.take_slot(BucketKey::Source(v6_b), 2, now));
        assert_eq!(limiter.source_buckets.lock().unwrap().len(), 1);

        // Saturate anonymous source buckets completely.
        assert!(limiter.take_slot(BucketKey::Source("192.0.2.9".parse().unwrap()), 1, now));
        assert!(!limiter.take_slot(BucketKey::Source("192.0.2.10".parse().unwrap()), 1, now));
        // Authenticated account buckets stay completely isolated and admitted.
        let acct = [7u8; 32];
        assert!(limiter.take_slot(BucketKey::Account(acct), 2, now));
    }

    #[test]
    fn account_budget_is_normalized_private_and_independent_of_source() {
        let limiter = limiter(8);
        let a = limiter
            .account_digest(br#"{"email":" Victim@Example.COM "}"#)
            .unwrap();
        let b = limiter
            .account_digest(br#"{"email":"victim@example.com"}"#)
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a,
            limiter
                .query_account_digest("email=Victim%40Example.COM&token=opaque")
                .unwrap()
        );
        let now = Instant::now();
        for index in 1..=3 {
            assert!(limiter.take_slot(BucketKey::Source(IpAddr::from([192, 0, 2, index])), 2, now));
            assert_eq!(limiter.take_slot(BucketKey::Account(a), 2, now), index < 3);
        }
    }

    #[test]
    fn concurrent_admission_never_exceeds_budget() {
        let limiter = Arc::new(limiter(8));
        let now = Instant::now();
        let threads: [_; 32] = std::array::from_fn(|_| {
            let limiter = limiter.clone();
            std::thread::spawn(move || {
                limiter.take_slot(BucketKey::Source("192.0.2.1".parse().unwrap()), 2, now)
            })
        });
        assert_eq!(
            threads
                .into_iter()
                .map(|thread| usize::from(thread.join().unwrap()))
                .sum::<usize>(),
            2
        );
    }

    #[test]
    fn concurrent_expensive_work_is_bounded_and_permits_return_on_drop() {
        let limiter = limiter(8);
        let permits: Vec<_> = (0..8)
            .map(|_| limiter.concurrency.clone().try_acquire_owned().unwrap())
            .collect();
        assert!(limiter.concurrency.try_acquire().is_err());
        drop(permits);
        assert!(limiter.concurrency.try_acquire().is_ok());
    }

    #[test]
    fn disable_requires_explicit_isolated_test_mode() {
        let config = AuthRateLimitConfig {
            disabled: true,
            ..AuthRateLimitConfig::default()
        };
        assert!(verified(config.clone()).is_err());
        assert!(AuthRateLimiter::new(config, SecurityMode::IsolatedTest).is_ok());
    }

    #[test]
    fn zero_browser_challenge_limit_is_rejected() {
        let config = AuthRateLimitConfig {
            browser_challenge_limit: 0,
            ..AuthRateLimitConfig::default()
        };
        assert!(verified(config).is_err());
    }

    #[tokio::test]
    async fn middleware_replays_bounded_body_and_cannot_be_bypassed_with_xff() {
        use axum::{middleware, routing::post, Extension, Json, Router};
        use tower::ServiceExt;
        let limiter = Arc::new(limiter(8));
        let app = Router::new()
            .route(
                "/api/auth/password/reset-request",
                post(|Json(value): Json<serde_json::Value>| async move {
                    assert_eq!(value["email"], "victim@example.com");
                    StatusCode::OK
                }),
            )
            .layer(middleware::from_fn(rate_limit_auth))
            .layer(Extension(limiter));
        for index in 1..=3 {
            let mut request = request_from("198.51.100.1:3000", &format!("192.0.2.{index}"));
            *request.method_mut() = axum::http::Method::POST;
            request
                .headers_mut()
                .insert("content-type", "application/json".parse().unwrap());
            *request.body_mut() = Body::from(r#"{"email":"victim@example.com"}"#);
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                if index <= 2 {
                    StatusCode::OK
                } else {
                    StatusCode::TOO_MANY_REQUESTS
                }
            );
        }
    }

    #[tokio::test]
    async fn get_body_cannot_override_verified_query_account_budget() {
        use axum::{middleware, routing::get, Extension, Router};
        use tower::ServiceExt;
        let app = Router::new()
            .route("/api/auth/verify", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn(rate_limit_auth))
            .layer(Extension(Arc::new(limiter(16))));
        for index in 1..=3 {
            let mut request = Request::builder()
                .uri("/api/auth/verify?email=victim%40example.com&token=opaque")
                .body(Body::from(format!(
                    r#"{{"email":"spoof{index}@example.com"}}"#
                )))
                .unwrap();
            request.extensions_mut().insert(ConnectInfo(
                format!("192.0.2.{index}:3000")
                    .parse::<SocketAddr>()
                    .unwrap(),
            ));
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                if index <= 2 {
                    StatusCode::OK
                } else {
                    StatusCode::TOO_MANY_REQUESTS
                }
            );
        }
    }

    fn headers_with_token(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-iam-internal-token", token.parse().expect("header"));
        headers
    }

    #[test]
    fn internal_token_equal() {
        configure_internal_service_token("iam-handler-unit-token").expect("same token");
        assert!(configure_internal_service_token("different-internal-token").is_err());
        // Once locked by a non-test mode, even allow_overwrite cannot replace a conflicting secret.
        assert!(super::configure_internal_service_token_with_mode(
            "different-internal-token",
            true
        )
        .is_err());
        assert!(
            super::configure_internal_service_token_with_mode("iam-handler-unit-token", true)
                .is_ok()
        );
        assert!(constant_time_token_eq(b"same-secret", b"same-secret"));
        assert_eq!(
            require_internal_service_token(&headers_with_token("iam-handler-unit-token")),
            Ok(())
        );
    }

    #[test]
    fn internal_token_different() {
        configure_internal_service_token("iam-handler-unit-token").expect("same token");
        assert!(!constant_time_token_eq(b"same-secret", b"diff-secret"));
        assert!(!constant_time_token_eq(
            b"iam-handler-unit-token",
            b"iam-handler-unit-tokeX"
        ));
        assert_eq!(
            require_internal_service_token(&HeaderMap::new()),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            require_internal_service_token(&headers_with_token("iam-handler-unit-tokeX")),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            require_internal_service_token(&headers_with_token("wrong-handler-unit-token")),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn internal_token_different_length() {
        configure_internal_service_token("iam-handler-unit-token").expect("same token");
        assert!(!constant_time_token_eq(b"short", b"much-longer-token"));
        assert!(!constant_time_token_eq(b"much-longer-token", b"short"));
        assert_eq!(
            require_internal_service_token(&headers_with_token("short")),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn bucket_slot_resets_expired_key_and_sweeps_expired_entries_at_capacity() {
        let buckets = std::sync::Mutex::new(std::collections::HashMap::new());
        let start = Instant::now();
        let window = Duration::from_secs(60);
        // Fill to capacity = 2 with two distinct keys.
        assert!(AuthRateLimiter::take_bucket_slot(
            &buckets, "k1", 1, window, 2, start
        ));
        assert!(!AuthRateLimiter::take_bucket_slot(
            &buckets, "k1", 1, window, 2, start
        ));
        assert!(AuthRateLimiter::take_bucket_slot(
            &buckets, "k2", 1, window, 2, start
        ));
        // Capacity full with live buckets refuses a 3rd key without evicting live ones.
        assert!(!AuthRateLimiter::take_bucket_slot(
            &buckets, "k3", 1, window, 2, start
        ));
        // After window elapses, existing key resets in O(1) and capacity sweep frees expired entries.
        let later = start + window;
        assert!(AuthRateLimiter::take_bucket_slot(
            &buckets, "k1", 1, window, 2, later
        ));
        assert!(AuthRateLimiter::take_bucket_slot(
            &buckets, "k3", 1, window, 2, later
        ));
    }
}
