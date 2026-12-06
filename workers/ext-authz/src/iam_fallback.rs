use crate::clock::{boot_time, within_boot_budget};
use crate::postgres_replica::{iam_https_client, reserved_iam_https_client};
use crate::replica_proof::{canonical_epoch, BrowserSession};
use reqwest::{
    header::{HeaderName, HeaderValue},
    Client, StatusCode, Url,
};
use rustycog::{
    config::SessionLivenessConfig,
    http::{
        SessionLivenessChecker, SessionLivenessDecision, SessionLivenessError,
        SessionLivenessOutcome, SessionLivenessQuery,
    },
};
use serde::Deserialize;
use std::{path::Path, sync::Mutex, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{timeout_at, Instant},
};

const RESERVED_PATH: &str = "/iam/internal/auth/session-liveness/fallback";
const RESERVED_HEADER: &str = "x-iam-session-fallback-token";
const BROWSER_RESERVED_PATH: &str = "/iam/internal/auth/browser-session/fallback";
const BROWSER_LOOKUP_BUDGET: Duration = Duration::from_millis(600);
const MAX_BROWSER_VIEW: usize = 4096;

pub struct IamFallback {
    http: Client,
    endpoint: Url,
    header: HeaderName,
    token: HeaderValue,
    timeout: Duration,
}

impl IamFallback {
    pub(super) fn browser(&self) -> BrowserFallback {
        let mut endpoint = self.endpoint.clone();
        endpoint.set_path(BROWSER_RESERVED_PATH);
        BrowserFallback::new(self.http.clone(), endpoint, self.token.clone())
    }

    pub(super) fn reserved_from_env() -> Result<Self, String> {
        let endpoint = std::env::var("EXT_AUTHZ_RESERVED_FALLBACK_URL").ok();
        let token = std::env::var("EXT_AUTHZ_RESERVED_FALLBACK_TOKEN").ok();
        if token.is_some() && token == std::env::var("EXT_AUTHZ_CHECKPOINT_TOKEN").ok() {
            return Err(
                "reserved fallback capability must differ from checkpoint capability".into(),
            );
        }
        let ca = std::env::var_os("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE");
        let identity = std::env::var_os("EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE");
        Self::new_reserved(
            endpoint.as_deref(),
            token.as_deref(),
            ca.as_deref().map(Path::new),
            identity.as_deref().map(Path::new),
        )
    }

    fn new_reserved(
        endpoint: Option<&str>,
        token: Option<&str>,
        ca: Option<&Path>,
        identity: Option<&Path>,
    ) -> Result<Self, String> {
        let endpoint = endpoint
            .filter(|raw| {
                // Validate the raw path before the URL parser can normalize it.
                raw.strip_prefix("https://")
                    .and_then(|rest| rest.split_once('/'))
                    .is_some_and(|(authority, path)| {
                        !authority.is_empty()
                            && !authority.contains(['@', '\\', '%'])
                            && !authority
                                .chars()
                                .any(|c| c.is_whitespace() || c.is_control())
                            && path == &RESERVED_PATH[1..]
                    })
            })
            .and_then(|raw| Url::parse(raw).ok())
            .filter(|url| url.host().is_some() && url.path() == RESERVED_PATH)
            .ok_or("reserved fallback requires the exact private HTTPS IAM fallback URL")?;
        let token = fallback_token(token)?;
        let ca = ca.ok_or("EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE is required")?;
        let identity = identity.ok_or("EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE is required")?;
        let http = reserved_iam_https_client(ca, identity)?;
        Ok(Self::reserved_request(http, endpoint, token))
    }

    const fn reserved_request(http: Client, endpoint: Url, token: HeaderValue) -> Self {
        Self {
            http,
            endpoint,
            header: HeaderName::from_static(RESERVED_HEADER),
            token,
            // Authority enforces the shorter end-to-end dispatch budget.
            timeout: Duration::from_secs(2),
        }
    }

    pub(super) fn new(config: &SessionLivenessConfig) -> Result<Self, String> {
        let endpoint = config
            .endpoint
            .as_deref()
            .and_then(|value| Url::parse(value).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.path() == "/iam/internal/auth/session-liveness"
            })
            .ok_or("replica mode requires the private HTTPS IAM liveness fallback URL")?;
        let header = HeaderName::from_bytes(
            config
                .token_header
                .as_deref()
                .unwrap_or("x-iam-internal-token")
                .as_bytes(),
        )
        .map_err(|_| "invalid fallback capability header")?;
        let token = config
            .token_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok());
        let token = fallback_token(token.as_deref())?;
        let timeout = Duration::from_millis(config.timeout_ms.unwrap_or(2_000));
        if timeout.is_zero() {
            return Err("liveness timeout must be positive".into());
        }
        let http = iam_https_client(
            "EXT_AUTHZ_LIVENESS_CA_FILE",
            "EXT_AUTHZ_LIVENESS_IDENTITY_FILE",
        )?;
        Ok(Self {
            http,
            endpoint,
            header,
            token,
            timeout,
        })
    }
}

pub(super) struct BrowserFallback {
    http: Client,
    endpoint: Url,
    token: HeaderValue,
    next_dispatch: Mutex<Instant>,
    slots: Semaphore,
}

impl BrowserFallback {
    pub(super) fn new(http: Client, endpoint: Url, token: HeaderValue) -> Self {
        Self {
            http,
            endpoint,
            token,
            next_dispatch: Mutex::new(Instant::now()),
            slots: Semaphore::new(8),
        }
    }

    pub(super) async fn lookup(
        &self,
        digest: &[u8; 32],
        confirming_logout: bool,
    ) -> Result<Option<BrowserSession>, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let _slot = self.slots.try_acquire().map_err(|_| unavailable)?;
        let boot_started = boot_time();
        let start = Instant::now();
        {
            let mut next_dispatch = self.next_dispatch.lock().map_err(|_| unavailable)?;
            if start < *next_dispatch {
                return Err(unavailable);
            }
            *next_dispatch = start + Duration::from_millis(25);
        }
        let deadline = start + BROWSER_LOOKUP_BUDGET;
        let view = timeout_at(deadline, self.fetch(digest, confirming_logout))
            .await
            .map_err(|_| unavailable)?;
        if Instant::now() >= deadline || !within_boot_budget(boot_started, BROWSER_LOOKUP_BUDGET) {
            return Err(unavailable);
        }
        view
    }

    async fn fetch(
        &self,
        digest: &[u8; 32],
        confirming_logout: bool,
    ) -> Result<Option<BrowserSession>, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let mut response = self
            .http
            .post(self.endpoint.clone())
            .header(RESERVED_HEADER, self.token.clone())
            .json(&serde_json::json!({ "digest": hex::encode(digest), "confirming_logout": confirming_logout }))
            .send()
            .await
            .map_err(|_| unavailable)?;
        match response.status() {
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::OK => {}
            _ => return Err(unavailable),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable)? {
            if chunk.len() > MAX_BROWSER_VIEW - body.len() {
                return Err(unavailable);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| unavailable)
    }
}

fn fallback_token(value: Option<&str>) -> Result<HeaderValue, String> {
    let mut token = value
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| HeaderValue::from_str(value).ok())
        .ok_or("missing or invalid fallback capability")?;
    token.set_sensitive(true);
    Ok(token)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Live,
    Revoked,
}

#[derive(Deserialize)]
struct Reply {
    decision: Decision,
    current_epoch: Option<String>,
}

impl Reply {
    fn checked(self, claim: Option<u64>) -> Option<SessionLivenessOutcome> {
        if self.current_epoch.is_none() && matches!(self.decision, Decision::Revoked) {
            return Some(SessionLivenessOutcome::new(
                SessionLivenessDecision::Revoked,
            ));
        }
        let epoch = canonical_epoch(self.current_epoch.as_deref()?)?;
        let live = matches!(self.decision, Decision::Live);
        if live != (claim.unwrap_or(0) == epoch) {
            return None;
        }
        let decision = if live {
            SessionLivenessDecision::Live
        } else {
            SessionLivenessDecision::Revoked
        };
        Some(SessionLivenessOutcome::with_current_epoch(decision, epoch))
    }
}

#[async_trait::async_trait]
impl SessionLivenessChecker for IamFallback {
    async fn check(
        &self,
        query: &SessionLivenessQuery,
    ) -> Result<SessionLivenessOutcome, SessionLivenessError> {
        let mut body = serde_json::json!({"issuer": query.issuer, "subject": query.subject});
        if let Some(epoch) = query.auth_epoch {
            body["auth_epoch"] = serde_json::json!(epoch.to_string());
        }
        let mut response = self
            .http
            .post(self.endpoint.clone())
            .timeout(self.timeout)
            .header(self.header.clone(), self.token.clone())
            .json(&body)
            .send()
            .await
            .map_err(|_| SessionLivenessError::unavailable("liveness request failed"))?;
        if response.status() != StatusCode::OK {
            return Err(SessionLivenessError::unavailable(
                "liveness authority cannot decide",
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| SessionLivenessError::unavailable("liveness body read failed"))?
        {
            if chunk.len() > 1024_usize.saturating_sub(bytes.len()) {
                return Err(SessionLivenessError::unavailable(
                    "liveness body exceeds limit",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Reply>(&bytes)
            .ok()
            .and_then(|reply| reply.checked(query.auth_epoch))
            .ok_or_else(|| SessionLivenessError::unavailable("invalid liveness response"))
    }
}

#[cfg(test)]
mod tests {
    use super::{IamFallback, Reply, RESERVED_PATH};
    use crate::postgres_replica::iam_http_policy;
    use axum::{
        http::{header::LOCATION, HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
        Json, Router,
    };
    use reqwest::header::{HeaderName, HeaderValue};
    use rustycog::{
        config::SessionLivenessConfig,
        http::{
            SessionLivenessChecker, SessionLivenessDecision, SessionLivenessError,
            SessionLivenessQuery,
        },
    };
    use std::{
        path::Path,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };
    use uuid::Uuid;

    const URL_REJECTED: &str = "replica mode requires the private HTTPS IAM liveness fallback URL";
    const CAPABILITY_REQUIRED: &str = "missing or invalid fallback capability";
    const RESERVED_URL: &str =
        "https://relay.example.test:18447/iam/internal/auth/session-liveness/fallback";

    fn fallback_config(endpoint: &str) -> SessionLivenessConfig {
        // Omit the token input deliberately. The next validation error shows
        // that the URL passed, without reading the environment or building TLS.
        SessionLivenessConfig {
            endpoint: Some(endpoint.into()),
            ..SessionLivenessConfig::default()
        }
    }

    #[test]
    fn legacy_fallback_exact_https_path_reaches_capability_validation() {
        let config =
            fallback_config("https://relay.example.test:18447/iam/internal/auth/session-liveness");
        assert_eq!(
            IamFallback::new(&config).err().as_deref(),
            Some(CAPABILITY_REQUIRED)
        );
    }

    #[test]
    fn legacy_fallback_rejects_alternate_urls_before_capability_validation() {
        for endpoint in [
            "http://relay.example.test:18447/iam/internal/auth/session-liveness",
            "https://user@relay.example.test:18447/iam/internal/auth/session-liveness",
            "https://relay.example.test:18447/iam/internal/auth/session-liveness?mode=legacy",
            "https://relay.example.test:18447/iam/internal/auth/session-liveness#fragment",
            "https://relay.example.test:18447/iam/internal/auth/session-liveness/",
            "https://relay.example.test:18447/iam/internal/auth/session-liveness/checkpoint",
        ] {
            assert_eq!(
                IamFallback::new(&fallback_config(endpoint))
                    .err()
                    .as_deref(),
                Some(URL_REJECTED),
                "fixture URL must be rejected at the URL gate: {endpoint}"
            );
        }
    }

    #[test]
    fn reserved_fallback_https_path_should_reach_capability_validation() {
        assert_eq!(
            IamFallback::new_reserved(Some(RESERVED_URL), None, None, None)
                .err()
                .as_deref(),
            Some(CAPABILITY_REQUIRED),
            "reserved HTTPS path should pass URL validation in reserved mode"
        );
        assert_eq!(
            IamFallback::new(&fallback_config(RESERVED_URL))
                .err()
                .as_deref(),
            Some(URL_REJECTED)
        );
    }

    #[test]
    fn reserved_fallback_rejects_raw_url_aliases() {
        for url in [
            "https://relay.test/iam/internal/auth/session-liveness",
            "https://relay.test/iam/internal/auth/session-liveness/checkpoint",
            "https://relay.test/iam/internal/auth/session-liveness/%66allback",
            "https://relay.test/iam/internal/auth/session-liveness/extra/../fallback",
            "https://relay.test/iam/internal/auth/session-liveness/fall\tback",
            "https://relay.test/iam/internal/auth/session-liveness/fallback/",
            "https://relay.test/iam/internal/auth/session-liveness/fallback?query",
            "https://relay.test/iam/internal/auth/session-liveness/fallback#fragment",
            "https://@relay.test/iam/internal/auth/session-liveness/fallback",
            "http://relay.test/iam/internal/auth/session-liveness/fallback",
        ] {
            assert_eq!(
                IamFallback::new_reserved(Some(url), None, None, None)
                    .err()
                    .as_deref(),
                Some("reserved fallback requires the exact private HTTPS IAM fallback URL"),
                "fixture URL must be rejected at the URL gate: {url:?}"
            );
        }
    }

    #[test]
    fn reserved_fallback_requires_capability_and_both_tls_inputs() {
        for invalid in [" ", "one\r\ntwo"] {
            assert_eq!(
                IamFallback::new_reserved(Some(RESERVED_URL), Some(invalid), None, None)
                    .err()
                    .as_deref(),
                Some(CAPABILITY_REQUIRED)
            );
        }
        let path = Path::new("fixture.pem");
        for (ca, identity, expected) in [
            (
                None,
                Some(path),
                "EXT_AUTHZ_RESERVED_FALLBACK_CA_FILE is required",
            ),
            (
                Some(path),
                None,
                "EXT_AUTHZ_RESERVED_FALLBACK_IDENTITY_FILE is required",
            ),
        ] {
            assert_eq!(
                IamFallback::new_reserved(Some(RESERVED_URL), Some("fixture"), ca, identity)
                    .err()
                    .as_deref(),
                Some(expected)
            );
        }
    }

    fn query() -> SessionLivenessQuery {
        SessionLivenessQuery {
            issuer: "https://iam.example.test".into(),
            subject: Uuid::new_v4(),
            auth_epoch: Some(0),
        }
    }

    #[tokio::test]
    async fn reserved_fallback_does_not_follow_redirects() {
        for status in [
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::PERMANENT_REDIRECT,
        ] {
            let origin_calls = Arc::new(AtomicUsize::new(0));
            let target_calls = Arc::new(AtomicUsize::new(0));
            let query = query();
            let expected = serde_json::json!({
                "issuer": query.issuer,
                "subject": query.subject,
                "auth_epoch": "0",
            });
            let app = Router::new()
                .route(
                    RESERVED_PATH,
                    post({
                        let calls = origin_calls.clone();
                        move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                            let calls = calls.clone();
                            let expected = expected.clone();
                            async move {
                                calls.fetch_add(1, Ordering::SeqCst);
                                assert_eq!(headers["x-iam-session-fallback-token"], "fixture");
                                assert!(!headers.contains_key("authorization"));
                                assert!(!headers.contains_key("x-iam-internal-token"));
                                assert_eq!(body, expected);
                                (status, [(LOCATION, "/positive")])
                            }
                        }
                    }),
                )
                .route(
                    "/positive",
                    post({
                        let calls = target_calls.clone();
                        move || {
                            let calls = calls.clone();
                            async move {
                                calls.fetch_add(1, Ordering::SeqCst);
                                Json(serde_json::json!({"decision": "live", "current_epoch": "0"}))
                            }
                        }
                    }),
                );
            let server = axum_test::TestServer::builder()
                .http_transport()
                .build(app)
                .expect("local authority");
            let endpoint = server.server_url(RESERVED_PATH).expect("authority URL");
            let mut fallback = IamFallback::reserved_request(
                iam_http_policy().build().expect("worker HTTP policy"),
                endpoint,
                HeaderValue::from_static("fixture"),
            );
            assert!(matches!(
                fallback.check(&query).await,
                Err(SessionLivenessError::Unavailable { .. })
            ));
            assert_eq!(origin_calls.load(Ordering::SeqCst), 1);
            assert_eq!(target_calls.load(Ordering::SeqCst), 0);

            fallback.http = iam_http_policy()
                .redirect(reqwest::redirect::Policy::limited(1))
                .build()
                .expect("redirect-enabled control");
            assert_eq!(
                fallback
                    .check(&query)
                    .await
                    .expect("redirect control")
                    .decision,
                SessionLivenessDecision::Live
            );
            assert_eq!(origin_calls.load(Ordering::SeqCst), 2);
            assert_eq!(target_calls.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn reserved_fallback_does_not_replay_a_retryable_response() {
        let calls = Arc::new(AtomicUsize::new(0));
        let app = Router::new().route(
            RESERVED_PATH,
            post({
                let calls = calls.clone();
                move || {
                    let calls = calls.clone();
                    async move {
                        let attempt = calls.fetch_add(1, Ordering::SeqCst);
                        if attempt < 2 {
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            Json(serde_json::json!({"decision": "live", "current_epoch": "0"}))
                                .into_response()
                        }
                    }
                }
            }),
        );
        let server = axum_test::TestServer::builder()
            .http_transport()
            .build(app)
            .expect("local authority");
        let endpoint = server.server_url(RESERVED_PATH).expect("authority URL");
        let retry_once =
            reqwest::retry::for_host(endpoint.host_str().expect("fixture host").to_owned())
                .no_budget()
                .max_retries_per_request(1)
                .classify_fn(|attempt| {
                    if attempt.status() == Some(StatusCode::SERVICE_UNAVAILABLE) {
                        attempt.retryable()
                    } else {
                        attempt.success()
                    }
                });
        let mut fallback = IamFallback::reserved_request(
            iam_http_policy().build().expect("worker HTTP policy"),
            endpoint,
            HeaderValue::from_static("fixture"),
        );
        let query = query();
        assert!(matches!(
            fallback.check(&query).await,
            Err(SessionLivenessError::Unavailable { .. })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        fallback.http = iam_http_policy()
            .retry(retry_once)
            .build()
            .expect("retry control");
        assert_eq!(
            fallback
                .check(&query)
                .await
                .expect("replay control")
                .decision,
            SessionLivenessDecision::Live
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn fallback_does_not_accept_a_positive_reply_after_the_configured_timeout() {
        let app = Router::new().route(
            "/liveness",
            post(|| async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                Json(serde_json::json!({"decision": "live", "current_epoch": "0"}))
            }),
        );
        let server = axum_test::TestServer::builder()
            .http_transport()
            .build(app)
            .expect("local authority");
        let mut fallback = IamFallback {
            http: iam_http_policy().build().expect("worker HTTP policy"),
            endpoint: server.server_url("/liveness").expect("local authority URL"),
            header: HeaderName::from_static("x-test-workload-token"),
            token: HeaderValue::from_static("fixture"),
            timeout: Duration::from_millis(50),
        };
        let query = SessionLivenessQuery {
            issuer: "https://iam.example.test".into(),
            subject: Uuid::new_v4(),
            auth_epoch: None,
        };
        assert!(matches!(
            fallback.check(&query).await,
            Err(SessionLivenessError::Unavailable { .. })
        ));
        fallback.timeout = Duration::from_secs(2);
        assert_eq!(
            fallback
                .check(&query)
                .await
                .expect("positive control")
                .decision,
            SessionLivenessDecision::Live
        );
    }

    #[test]
    fn fallback_allows_only_a_matching_canonical_epoch() {
        for (body, claim, expected) in [
            (
                r#"{"decision":"live","current_epoch":"0"}"#,
                None,
                Some(SessionLivenessDecision::Live),
            ),
            (r#"{"decision":"live","current_epoch":"1"}"#, Some(2), None),
            (r#"{"decision":"live","current_epoch":"01"}"#, Some(1), None),
            (r#"{"decision":"live"}"#, None, None),
            (r#"{"decision":"not_applicable"}"#, None, None),
            (
                r#"{"decision":"revoked"}"#,
                None,
                Some(SessionLivenessDecision::Revoked),
            ),
            (
                r#"{"decision":"revoked","current_epoch":"1"}"#,
                Some(0),
                Some(SessionLivenessDecision::Revoked),
            ),
        ] {
            let decision = serde_json::from_str::<Reply>(body)
                .ok()
                .and_then(|reply| reply.checked(claim))
                .map(|outcome| outcome.decision);
            assert_eq!(decision, expected);
        }
    }
}
