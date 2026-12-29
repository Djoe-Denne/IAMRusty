use super::{invalid_request, unavailable, BrowserRejection};
use crate::rate_limit::AuthRateLimiter;
use axum::{
    extract::Request,
    http::{Extensions, HeaderMap, Method, StatusCode},
};
use iam_application::usecase::browser_session::BrowserSessionUseCase;
use iam_domain::port::browser_session::{BrowserOperation, BrowserSessionError};
use rustycog::http::PeerClientCertificate;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub struct BrowserHttpContext {
    pub(super) service: Arc<BrowserSessionUseCase>,
    pub(super) limiter: Arc<AuthRateLimiter>,
    origin: String,
    replicated_account: bool,
    enterprise_sign_in: bool,
    pub(super) slots: Semaphore,
    attempts: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

#[derive(Clone, Copy)]
pub(super) struct TlsListener;

impl BrowserHttpContext {
    /// Validate the configured external origin independently of transport metadata.
    ///
    /// # Errors
    /// Returns a static error when the configured URL is not a canonical origin.
    pub fn new(
        service: Arc<BrowserSessionUseCase>,
        public_base_url: &str,
        limiter: Arc<AuthRateLimiter>,
    ) -> Result<Self, &'static str> {
        let origin = Self::canonical_origin(public_base_url)?;
        Ok(Self {
            service,
            limiter,
            origin,
            replicated_account: false,
            enterprise_sign_in: false,
            slots: Semaphore::new(32),
            attempts: Mutex::new(HashMap::new()),
        })
    }

    /// Select the mesh-authenticated account route for an edge qualification.
    #[must_use]
    pub const fn with_replicated_account(mut self) -> Self {
        self.replicated_account = true;
        self
    }

    pub(crate) const fn replicated_account(&self) -> bool {
        self.replicated_account
    }

    #[must_use]
    pub const fn with_enterprise_sign_in(mut self, enabled: bool) -> Self {
        self.enterprise_sign_in = enabled;
        self
    }

    pub(super) const fn enterprise_sign_in(&self) -> bool {
        self.enterprise_sign_in
    }

    /// Normalize an explicit HTTP(S) origin without trusting request headers.
    ///
    /// # Errors
    /// Rejects credentials, non-root paths, queries, fragments and malformed URLs.
    pub fn canonical_origin(public_base_url: &str) -> Result<String, &'static str> {
        let url = url::Url::parse(public_base_url).map_err(|_| "invalid browser origin")?;
        if public_base_url.trim() != public_base_url
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
            || !matches!(url.scheme(), "http" | "https")
        {
            return Err("invalid browser origin");
        }
        Ok(url.origin().ascii_serialization())
    }

    pub(super) fn check(&self, request: &Request) -> Result<(), BrowserRejection> {
        if !self.accepts_transport(request.extensions()) {
            return Err(unavailable());
        }
        let expected = if request.uri().path().ends_with("/account") {
            "GET"
        } else {
            "POST"
        };
        if request.method().as_str() != expected {
            return Err(BrowserRejection(
                StatusCode::METHOD_NOT_ALLOWED,
                "invalid_request",
            ));
        }
        let headers = request.headers();
        check_origin(headers, &self.origin, request.method())?;
        if request.uri().query().is_some() {
            return Err(invalid_request());
        }
        if request.method() == "POST"
            && !one_header(headers, "content-type")?.is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
            })
        {
            return Err(invalid_request());
        }
        Ok(())
    }

    pub(crate) fn check_lifecycle(&self, request: &Request) -> Result<(), BrowserRejection> {
        if !self.accepts_transport(request.extensions()) {
            return Err(unavailable());
        }
        let expected = if request
            .uri()
            .path()
            .ends_with("/account-lifecycle/follow-up/status")
        {
            "GET"
        } else {
            "POST"
        };
        if request.method().as_str() != expected {
            return Err(BrowserRejection(
                StatusCode::METHOD_NOT_ALLOWED,
                "invalid_request",
            ));
        }
        let headers = request.headers();
        check_origin(headers, &self.origin, request.method())?;
        if request.uri().query().is_some() {
            return Err(invalid_request());
        }
        if request.method() == "POST"
            && !one_header(headers, "content-type")?.is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
            })
        {
            return Err(invalid_request());
        }
        Ok(())
    }

    pub(super) fn source(&self, request: &Request) -> Result<IpAddr, BrowserRejection> {
        self.limiter.source(request).map_err(|_| unavailable())
    }

    pub(crate) fn accepts_transport(&self, extensions: &Extensions) -> bool {
        secure_transport(&self.origin, extensions)
    }

    pub(super) async fn charge_pending(
        &self,
        extensions: &Extensions,
        headers: &HeaderMap,
    ) -> Result<(), BrowserRejection> {
        let peer = self
            .limiter
            .source_from(extensions, headers)
            .map_err(|_| unavailable())?;
        self.charge(peer).await
    }

    pub(super) async fn charge(&self, peer: IpAddr) -> Result<(), BrowserRejection> {
        charge_peer(&self.limiter, &self.attempts, peer).await
    }
}

async fn charge_peer(
    limiter: &AuthRateLimiter,
    attempts: &Mutex<HashMap<IpAddr, (Instant, u32)>>,
    peer: IpAddr,
) -> Result<(), BrowserRejection> {
    limiter
        .admit_anonymous_challenge(peer)
        .await
        .map_err(admission_error)?;
    if limiter.has_shared_admission() {
        return Ok(());
    }
    charge_attempts(
        attempts,
        crate::rate_limit::normalize_source_ip(peer),
        limiter.window(),
        limiter.browser_challenge_limit(),
    )
}

pub(super) const fn admission_error(status: StatusCode) -> BrowserSessionError {
    match status {
        StatusCode::TOO_MANY_REQUESTS => BrowserSessionError::Throttled,
        _ => BrowserSessionError::Unavailable,
    }
}

/// A pending proof, including MFA, never inherits authority from a cookie.
/// A session challenge has no proof yet and cannot spend a principal's quota.
pub(super) fn challenge_reference(
    operation: BrowserOperation,
    reference: Option<&str>,
) -> Result<Option<[u8; 32]>, BrowserSessionError> {
    if operation.uses_pending_reference() {
        return Ok(None);
    }
    let reference = reference.ok_or(BrowserSessionError::SessionUnavailable)?;
    browser_session_proof::reference::session_digest(reference)
        .map(Some)
        .map_err(|_| BrowserSessionError::SessionUnavailable)
}

fn charge_attempts(
    attempts: &Mutex<HashMap<IpAddr, (Instant, u32)>>,
    peer: IpAddr,
    window: Duration,
    limit: u32,
) -> Result<(), BrowserRejection> {
    let now = Instant::now();
    let mut attempts = attempts.lock().map_err(|_| unavailable())?;
    attempts.retain(|_, (start, _)| now.duration_since(*start) < window);
    if !attempts.contains_key(&peer) && attempts.len() >= 1024 {
        return Err(BrowserSessionError::Throttled.into());
    }
    let (_, count) = attempts.entry(peer).or_insert((now, 0));
    if *count >= limit {
        return Err(BrowserSessionError::Throttled.into());
    }
    *count += 1;
    drop(attempts);
    Ok(())
}

fn secure_transport(origin: &str, extensions: &Extensions) -> bool {
    // Both extensions are issued by the listener, never from forwarded headers.
    origin.starts_with("https://")
        && (extensions.get::<TlsListener>().is_some()
            || extensions.get::<PeerClientCertificate>().is_some())
}

fn check_origin(
    headers: &HeaderMap,
    expected: &str,
    method: &Method,
) -> Result<(), BrowserRejection> {
    let origin = one_header(headers, "origin")?;
    let site = one_header(headers, "sec-fetch-site")?;
    if site != Some("same-origin")
        || origin.is_some_and(|origin| origin != expected)
        || (method != Method::GET && origin != Some(expected))
    {
        return Err(BrowserRejection(StatusCode::FORBIDDEN, "csrf_rejected"));
    }
    Ok(())
}

pub(super) fn one_header<'a>(
    headers: &'a HeaderMap,
    name: &str,
) -> Result<Option<&'a str>, BrowserRejection> {
    let mut values = headers.get_all(name).iter();
    let first = values
        .next()
        .map(|value| value.to_str().map_err(|_| invalid_request()))
        .transpose()?;
    if values.next().is_some() {
        return Err(invalid_request());
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::{check_origin, one_header, secure_transport, BrowserHttpContext, TlsListener};
    use crate::browser_session::BrowserRejection;
    use axum::http::{Extensions, HeaderMap, Method, StatusCode};
    use rustycog::http::PeerClientCertificate;

    #[test]
    fn pending_factor_and_login_cannot_select_an_established_challenge_budget() {
        use super::challenge_reference;
        use iam_domain::port::browser_session::BrowserOperation as Op;

        let session = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        for operation in [
            Op::Password,
            Op::Signup,
            Op::Mfa,
            Op::Complete,
            Op::GithubStart,
        ] {
            assert_eq!(challenge_reference(operation, Some(session)).unwrap(), None);
        }
        for operation in [Op::Account, Op::Authenticator, Op::Renew, Op::Logout] {
            assert!(challenge_reference(operation, Some(session))
                .unwrap()
                .is_some());
            assert!(challenge_reference(operation, None).is_err());
            assert!(challenge_reference(operation, Some("invalid")).is_err());
        }
    }

    #[test]
    fn shared_budget_failure_is_not_a_credential_or_throttling_error() {
        use axum::response::IntoResponse as _;
        let down = BrowserRejection::from(super::admission_error(StatusCode::SERVICE_UNAVAILABLE));
        assert_eq!(down.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(down.1, "authentication_unavailable");
        let exhausted =
            BrowserRejection::from(super::admission_error(StatusCode::TOO_MANY_REQUESTS));
        let response = exhausted.into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()["retry-after"], "60");
    }

    fn headers(origin: Option<&str>, site: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(origin) = origin {
            headers.insert("origin", origin.parse().unwrap());
        }
        if let Some(site) = site {
            headers.insert("sec-fetch-site", site.parse().unwrap());
        }
        headers
    }

    #[test]
    fn browser_session_origin_and_metadata_are_independent_fences() {
        let expected = "https://iam.example.invalid";
        assert!(check_origin(
            &headers(Some(expected), Some("same-origin")),
            expected,
            &Method::POST
        )
        .is_ok());
        for (origin, site) in [
            (Some("https://foreign.example.invalid"), Some("same-origin")),
            (Some(expected), Some("cross-site")),
            (None, Some("same-origin")),
            (Some(expected), None),
        ] {
            let result = check_origin(&headers(origin, site), expected, &Method::POST);
            assert!(matches!(
                result,
                Err(BrowserRejection(StatusCode::FORBIDDEN, "csrf_rejected"))
            ));
        }
    }

    #[test]
    fn browser_session_get_still_requires_same_origin_metadata() {
        let expected = "https://iam.example.invalid";
        assert!(check_origin(&headers(None, Some("same-origin")), expected, &Method::GET).is_ok());
        assert!(check_origin(&headers(None, None), expected, &Method::GET).is_err());
        assert!(check_origin(
            &headers(Some("https://foreign.example.invalid"), Some("same-origin")),
            expected,
            &Method::GET
        )
        .is_err());
    }

    #[test]
    fn browser_session_canonical_origin_rejects_authority_and_path_input() {
        assert_eq!(
            BrowserHttpContext::canonical_origin("https://IAM.example.invalid:443/").unwrap(),
            "https://iam.example.invalid"
        );
        for origin in [
            "https://user@iam.example.invalid",
            "https://iam.example.invalid/path",
            "https://iam.example.invalid?query",
            "https://iam.example.invalid#fragment",
            " https://iam.example.invalid",
            "file:///iam",
        ] {
            assert!(BrowserHttpContext::canonical_origin(origin).is_err());
        }
    }

    #[test]
    fn browser_session_rejects_duplicate_authority_headers() {
        let mut headers = headers(Some("https://iam.example.invalid"), Some("same-origin"));
        headers.append("origin", "https://iam.example.invalid".parse().unwrap());
        assert!(one_header(&headers, "origin").is_err());
    }

    #[test]
    fn browser_sessions_require_https_and_accept_only_trusted_transport_metadata() {
        let origin = "https://iam.example.invalid";
        let mut transport = Extensions::new();
        assert!(!secure_transport(origin, &transport));
        transport.insert(TlsListener);
        assert!(secure_transport(origin, &transport));
        transport.remove::<TlsListener>();
        transport.insert(PeerClientCertificate { der: vec![] });
        assert!(secure_transport(origin, &transport));
        assert!(!secure_transport("http://iam.example.invalid", &transport));
    }

    #[tokio::test]
    async fn browser_challenge_charge_enforces_configured_limit() {
        let peer: std::net::IpAddr = "198.51.100.10".parse().unwrap();
        let limiter = crate::rate_limit::AuthRateLimiter::new(
            iam_configuration::security::AuthRateLimitConfig {
                browser_challenge_limit: 2,
                ..iam_configuration::security::AuthRateLimitConfig::default()
            },
            iam_configuration::security::SecurityMode::IsolatedTest,
        )
        .unwrap();
        let attempts = std::sync::Mutex::new(std::collections::HashMap::new());
        assert_eq!(limiter.browser_challenge_limit(), 2);
        assert_eq!(limiter.window(), std::time::Duration::from_secs(60));
        assert!(super::charge_peer(&limiter, &attempts, peer).await.is_ok());
        assert!(super::charge_peer(&limiter, &attempts, peer).await.is_ok());
        assert!(matches!(
            super::charge_peer(&limiter, &attempts, peer).await,
            Err(BrowserRejection(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts"
            ))
        ));
    }

    #[tokio::test]
    async fn shared_admission_browser_challenge_does_not_hit_1024_local_cap() {
        use rate_admission::{Admission, OperationPolicy, Service};

        let shared = Admission::fixture(Service::Iam, OperationPolicy::default());
        let limiter = crate::rate_limit::AuthRateLimiter::with_shared_for_test(
            iam_configuration::security::AuthRateLimitConfig {
                browser_challenge_limit: 5,
                browser_challenge_subnet_limit: Some(10),
                ..iam_configuration::security::AuthRateLimitConfig::default()
            },
            shared,
        );
        let attempts = std::sync::Mutex::new(std::collections::HashMap::new());
        for idx in 0_u16..1030 {
            let hi = u8::try_from(idx >> 8).unwrap();
            let lo = u8::try_from(idx & 0xff).unwrap();
            let peer = std::net::IpAddr::from([10, hi, lo, 1]);
            super::charge_peer(&limiter, &attempts, peer)
                .await
                .expect("distinct subnet peer must not be locked out by 1024 local cap");
        }
        assert!(attempts.lock().unwrap().is_empty());
    }
}
