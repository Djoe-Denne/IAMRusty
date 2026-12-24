//! Envoy HTTP Check: 200 with a verified principal, 403 for rejection, 429
//! on exhaustion, or 503 for indeterminate liveness or admission.

use crate::admission::{admit_principal, budget_refusal, AdmissionError};
use crate::browser::{self, BrowserEdge};
use crate::clock::{boot_time, within_boot_budget};
use crate::config::{reserved_fallback_from_env, ExtAuthzConfig};
use crate::iam_fallback::BrowserFallback;
use crate::jwks_cache::{JwksCache, KeyStatus};
use crate::postgres_replica::ReplicaRuntime;
use crate::replica_proof::ReplicaAdmission;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::Router;
use browser_session_proof::reference::ADMITTED_BROWSER_SESSION;
use jsonwebtoken::decode_header;
use rate_admission::{Admission, Service};
use rustycog::http::UserIdExtractor;
use rustycog::permission::PrincipalPolicy;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{timeout_at, Instant};
use tracing::debug;

const CHECK_BUDGET: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum LivenessSource {
    None,
    Replica,
    Authority,
}

#[derive(Default)]
struct DecisionCounts {
    replica: AtomicU64,
    authority: AtomicU64,
    unavailable: AtomicU64,
}

impl DecisionCounts {
    fn record(&self, status: StatusCode, source: LivenessSource) {
        let counter = if status == StatusCode::SERVICE_UNAVAILABLE {
            &self.unavailable
        } else {
            match source {
                LivenessSource::Replica => &self.replica,
                LivenessSource::Authority => &self.authority,
                LivenessSource::None => return,
            }
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// Check service state: local JWKS cache + optional test kid registry.
#[derive(Clone)]
pub struct AuthzState {
    admission: Admission,
    cache: Arc<JwksCache>,
    audience: String,
    registry: HashMap<String, KeyStatus>,
    platform_issuer: String,
    replica: Option<Arc<ReplicaAdmission>>,
    browser: Option<Arc<BrowserEdge>>,
    decisions: Arc<DecisionCounts>,
}

impl AuthzState {
    #[cfg(test)]
    pub(super) fn with_browser_fixture(
        mut self,
        browser: BrowserEdge,
        replica: Arc<ReplicaAdmission>,
    ) -> Self {
        self.browser = Some(Arc::new(browser));
        self.replica = Some(replica);
        self
    }

    /// Compose the worker from environment before starting its background probes.
    ///
    /// `EXT_AUTHZ_RESERVED_FALLBACK=true` selects the reserved transport and
    /// requires `EXT_AUTHZ_RESERVED_FALLBACK_{URL,TOKEN,CA_FILE,IDENTITY_FILE}`
    /// in addition to the browser replica and platform issuer settings.
    /// Unset or `false` starts only the organization-bearer admission path.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid worker, replica or fallback configuration.
    pub fn startup_from_env(config: ExtAuthzConfig) -> Result<Self, String> {
        if !reserved_fallback_from_env(&config)? {
            return Self::new(config)?.with_browser_from_env(None);
        }

        let browser_fallback = BrowserFallback::reserved_from_env()?;
        let mut state = Self::new(config)?;
        let runtime =
            ReplicaRuntime::from_env()?.ok_or("reserved fallback requires replica admission")?;
        state.replica = Some(runtime.start());
        state.with_browser_from_env(Some(browser_fallback))
    }

    fn with_browser_from_env(mut self, fallback: Option<BrowserFallback>) -> Result<Self, String> {
        if let Some(browser) = BrowserEdge::from_env(fallback, self.admission.clone())? {
            if self.replica.is_none() || self.platform_issuer.is_empty() {
                return Err(
                    "browser admission requires replica admission and platform issuer".into(),
                );
            }
            self.browser = Some(Arc::new(browser));
        }
        Ok(self)
    }

    /// Whether this listener will accept established browser proofs.
    #[must_use]
    pub const fn browser_enabled(&self) -> bool {
        self.browser.is_some()
    }

    /// # Errors
    ///
    /// Returns an error if the required Redis, audience or JWKS configuration is invalid.
    pub fn new(config: ExtAuthzConfig) -> Result<Self, String> {
        let admission = Admission::from_env(Service::ExtAuthz)?;
        Self::with_admission(config, admission)
    }

    /// Compose Check with an explicitly constructed admission client.
    ///
    /// # Errors
    /// Rejects the wrong service role, missing audience, missing platform issuer,
    /// and invalid JWKS configuration.
    pub fn with_admission(config: ExtAuthzConfig, admission: Admission) -> Result<Self, String> {
        if admission.service() != Service::ExtAuthz {
            return Err("wrong admission service for Check".into());
        }
        if config.audience.trim().is_empty() {
            return Err("EXT_AUTHZ_AUDIENCE is required (fail-closed)".into());
        }
        if config.platform_issuer.is_empty()
            || config.platform_issuer.chars().any(char::is_whitespace)
        {
            return Err("EXT_AUTHZ_PLATFORM_ISSUER is required (fail-closed)".into());
        }
        let cache = JwksCache::new(
            config.jwks_url,
            config.poll_interval,
            config.negative_cache_ttl,
        )?;
        Ok(Self {
            admission,
            cache,
            audience: config.audience,
            platform_issuer: config.platform_issuer,
            replica: None,
            browser: None,
            decisions: Arc::new(DecisionCounts::default()),
            registry: HashMap::new(),
        })
    }

    #[must_use]
    pub fn with_kid_status(mut self, kid: impl Into<String>, status: KeyStatus) -> Self {
        self.registry.insert(kid.into(), status);
        self
    }

    /// Background JWKS poll (bin loop). Not invoked on Check when `kid` is known.
    pub async fn poll_jwks_if_due(&self) {
        self.cache.poll_if_due().await;
    }

    /// Emit process-lifetime counts without account, token, or credential fields.
    pub fn log_session_decisions(&self) {
        let proof_age = self
            .replica
            .as_ref()
            .and_then(|replica| replica.proof_age());
        tracing::info!(
            replica_decisions = self.decisions.replica.load(Ordering::Relaxed),
            authority_decisions = self.decisions.authority.load(Ordering::Relaxed),
            unavailable = self.decisions.unavailable.load(Ordering::Relaxed),
            proof_age_ms = ?proof_age.map(|age| age.as_millis()),
            "session admission totals"
        );
    }

    fn status_override(&self, kid: &str) -> Option<KeyStatus> {
        self.registry.get(kid).copied()
    }
}

/// HTTP Check router. `POST /` and `POST /check`, plus any other path/method
/// Envoy forwards (client path, including a doubled slash from `path_prefix: /`).
pub fn check_router(state: Arc<AuthzState>) -> Router {
    let mut router = Router::new()
        .route("/", post(check))
        .route("/check", post(check));
    if state.browser_enabled() {
        router = router.route(
            browser::CHALLENGE_PATH,
            post(issue_browser_challenge)
                .layer(DefaultBodyLimit::max(browser::CHALLENGE_BODY_LIMIT)),
        );
    }
    router
        // Envoy http_service forwards the client path (and `path_prefix: /`
        // yields `//…`). Check is not a dedicated URL.
        .fallback(check)
        .with_state(state)
}

async fn issue_browser_challenge(
    State(state): State<Arc<AuthzState>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let result = match (state.browser.as_ref(), state.replica.as_ref()) {
        (Some(browser), Some(replica)) => {
            browser
                .issue(replica, &state.platform_issuer, &uri, &headers, &body)
                .await
        }
        _ => Err(AdmissionError::Protocol(StatusCode::SERVICE_UNAVAILABLE)),
    };
    let mut response = result.unwrap_or_else(IntoResponse::into_response);
    browser::response_policy(&mut response);
    response
}

fn allow_browser_session(
    session: &crate::replica_proof::BrowserSession,
    path: &str,
) -> (StatusCode, HeaderMap) {
    let (status, mut headers) = allow(&session.issuer, &session.user_id.to_string());
    if status == StatusCode::OK {
        if path == browser::ACCOUNT_PATH {
            headers.insert(
                ADMITTED_BROWSER_SESSION,
                HeaderValue::from_static("verified"),
            );
        }
        if let Some(verified_at) = session.step_up_verified_at {
            if let Ok(ts) = HeaderValue::from_str(&verified_at.timestamp().to_string()) {
                headers.insert(
                    HeaderName::from_static(
                        browser_session_proof::step_up::STEP_UP_VERIFIED_AT_HEADER,
                    ),
                    ts,
                );
            }
        }
        headers.insert(
            "x-envoy-auth-headers-to-remove",
            HeaderValue::from_static("cookie,dpop,authorization"),
        );
    }
    (status, headers)
}

async fn check(
    State(state): State<Arc<AuthzState>>,
    method: Method,
    uri: Uri,
    incoming: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let boot_started = boot_time();
    let deadline = Instant::now() + CHECK_BUDGET;
    let mut source = LivenessSource::None;
    let decision = async {
        if state.browser.is_none()
            && matches!(uri.path(), browser::ACCOUNT_PATH | browser::CHALLENGE_PATH)
        {
            return unavailable("browser admission not configured");
        }
        if let Some(browser) = &state.browser {
            let Ok(digest) = browser::request_digest(&incoming) else {
                return deny("invalid session reference");
            };
            if digest.is_some()
                || incoming.contains_key("dpop")
                || uri.path() == browser::ACCOUNT_PATH
            {
                let Some(replica) = &state.replica else {
                    return unavailable("browser replica unavailable");
                };
                let Some(digest) = digest else {
                    return deny("missing session reference");
                };
                if !browser_session_proof::is_mutating_method(method.as_str()) && !body.is_empty() {
                    return deny("unexpected browser Check body");
                }
                return match browser
                    .admit(
                        replica,
                        &state.platform_issuer,
                        &method,
                        &uri,
                        &incoming,
                        digest,
                        &body,
                    )
                    .await
                {
                    Ok((session, from_replica)) => {
                        source = if from_replica {
                            LivenessSource::Replica
                        } else {
                            LivenessSource::Authority
                        };
                        allow_browser_session(&session, uri.path())
                    }
                    Err(AdmissionError::Budget(refusal)) => budget_refusal(refusal),
                    Err(AdmissionError::Protocol(StatusCode::SERVICE_UNAVAILABLE)) => {
                        unavailable("browser admission unavailable")
                    }
                    Err(_) => deny("browser proof rejected"),
                };
            }
        }
        decide(&state, &method, incoming).await
    };
    let response = match timeout_at(deadline, decision).await {
        Ok(response) if response.0 != StatusCode::OK => response,
        Ok(response)
            if Instant::now() < deadline && within_boot_budget(boot_started, CHECK_BUDGET) =>
        {
            response
        }
        Ok(_) | Err(_) => unavailable("Check deadline elapsed"),
    };
    state.decisions.record(response.0, source);
    response
}

async fn decide(
    state: &AuthzState,
    method: &Method,
    incoming: HeaderMap,
) -> (StatusCode, HeaderMap) {
    let mut headers = incoming;
    strip_all_x_principal(&mut headers);

    let Some(token) = bearer_token(&headers) else {
        return deny("missing bearer token");
    };

    let header = match decode_header(&token) {
        Ok(h) => h,
        Err(err) => return deny(&format!("undecodable JWT header: {err}")),
    };
    let Some(kid) = header.kid.clone() else {
        return deny("JWT header without kid");
    };

    let doc = match authorized_key_document(state, &kid).await {
        Ok(d) => d,
        Err(err) => return deny(&err),
    };
    let extractor = match verifier(state, &doc) {
        Ok(extractor) => extractor,
        Err(err) => return deny(&err),
    };

    let verified = match extractor.extract_verified_principal(&token).await {
        Ok(verified) if state.cache.still_authorizes(&kid, &doc) => verified,
        Ok(_) => return deny("JWKS authorization snapshot expired or replaced"),
        Err(err) => return deny(&format!("JWT rejected: {err}")),
    };

    if verified.principal.iss == state.platform_issuer {
        return deny("platform-user bearer admission is retired");
    }
    let principal = verified.principal;
    if let Err(refusal) =
        admit_principal(&state.admission, method, &principal.iss, principal.sub).await
    {
        return budget_refusal(refusal);
    }
    if !state.cache.still_authorizes(&kid, &doc) {
        return deny("JWKS authorization changed during admission");
    }
    let (status, mut headers) = allow(&principal.iss, &principal.sub.to_string());
    if status == StatusCode::OK {
        headers.insert(
            "x-envoy-auth-headers-to-remove",
            HeaderValue::from_static("authorization,cookie,dpop"),
        );
    }
    (status, headers)
}

async fn authorized_key_document(state: &AuthzState, kid: &str) -> Result<String, String> {
    if state.status_override(kid).is_some_and(KeyStatus::is_denied) {
        return Err(format!("kid {kid} denied by registry"));
    }
    let doc = state.cache.document_for_kid(kid).await?;
    if state
        .cache
        .status_for_kid(kid)
        .is_some_and(KeyStatus::is_denied)
    {
        return Err(format!("kid {kid} is not admitted for bearer requests"));
    }
    Ok(doc)
}

fn verifier(state: &AuthzState, doc: &str) -> Result<UserIdExtractor, String> {
    let extractor = UserIdExtractor::from_inline_jwks(doc, Some(state.audience.as_str()))
        .map_err(|error| format!("JWKS rejected: {error}"))?;
    let policy = PrincipalPolicy::new(state.platform_issuer.clone(), false)
        .map_err(|error| format!("platform policy rejected: {error}"))?;
    extractor
        .with_principal_policy(policy)
        .map_err(|error| format!("platform policy rejected: {error}"))
}

fn deny(reason: &str) -> (StatusCode, HeaderMap) {
    debug!(reason, "check denied");
    (StatusCode::FORBIDDEN, HeaderMap::new())
}

fn unavailable(reason: &str) -> (StatusCode, HeaderMap) {
    debug!(reason, "check unavailable");
    (StatusCode::SERVICE_UNAVAILABLE, HeaderMap::new())
}

fn allow(iss: &str, sub: &str) -> (StatusCode, HeaderMap) {
    let Ok(iss_value) = HeaderValue::from_str(iss) else {
        return deny("iss is not a valid header value");
    };
    let Ok(sub_value) = HeaderValue::from_str(sub) else {
        return deny("sub is not a valid header value");
    };
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("x-principal-iss"), iss_value);
    headers.insert(HeaderName::from_static("x-principal-sub"), sub_value);
    (StatusCode::OK, headers)
}

fn strip_all_x_principal(headers: &mut HeaderMap) {
    let doomed: Vec<HeaderName> = headers
        .keys()
        .filter(|k| k.as_str().to_ascii_lowercase().starts_with("x-principal-"))
        .cloned()
        .collect();
    for name in doomed {
        headers.remove(&name);
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .or_else(|| headers.get("authorization"))
        .and_then(|v| v.to_str().ok())?;
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

#[cfg(test)]
mod admission_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwks_fixtures::JwksFixtures;
    use base64::Engine;
    use rustycog::testing::http::jwt::{
        test_rs256_jwks_json as legacy_test_jwks, Rs256TokenOptions, TEST_JWT_AUDIENCE,
        TEST_PLATFORM_ISSUER, TEST_RS256_KID,
    };
    use serde_json::Value;
    use serial_test::serial;
    use std::time::Duration;
    use uuid::Uuid;

    const ORGANIZATION: &str = "d710db5b-4b24-4989-bc0c-54da9bcd8441";
    const ORGANIZATION_ISSUER: &str =
        "https://issuer.example/org/d710db5b-4b24-4989-bc0c-54da9bcd8441";

    fn create_rs256_jwt_token(user: Uuid) -> String {
        create_rs256_jwt_token_with_issuer(user, ORGANIZATION_ISSUER)
    }

    fn create_rs256_jwt_token_with_issuer(user: Uuid, issuer: &str) -> String {
        let token = rustycog::testing::http::jwt::create_rs256_jwt_token_with_options(
            user,
            Rs256TokenOptions {
                iss: Some(issuer),
                ..Rs256TokenOptions::default()
            },
        );
        let payload = token.split('.').nth(1).expect("fixture payload");
        let mut claims: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .unwrap(),
        )
        .unwrap();
        claims["org"] = ORGANIZATION.into();
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(
            rustycog::testing::http::jwt::test_rs256_private_pem().as_bytes(),
        )
        .unwrap();
        jsonwebtoken::encode(&jsonwebtoken::decode_header(&token).unwrap(), &claims, &key).unwrap()
    }

    fn test_rs256_jwks_json() -> String {
        let mut doc: Value = serde_json::from_str(&legacy_test_jwks()).expect("test JWKS");
        doc["keys"][0]["status"] = serde_json::json!("active");
        doc["keys"][0]["trust_scope"] = serde_json::json!("organization");
        doc["keys"][0]["organization_id"] = ORGANIZATION.into();
        doc["keys"][0]["iss"] = ORGANIZATION_ISSUER.into();
        doc.to_string()
    }

    #[tokio::test]
    async fn pure_verifier_rejects_expired_bad_signature_future_dates_and_wrong_owner() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let valid = serde_json::json!({"sub":Uuid::new_v4().to_string(), "iss":ORGANIZATION_ISSUER, "org": ORGANIZATION,
            "aud":TEST_JWT_AUDIENCE, "exp":now+3600, "iat":now, "jti":"fixture-id"});
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(
            rustycog::testing::http::jwt::test_rs256_private_pem().as_bytes(),
        )
        .unwrap();
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.typ = Some("aiforall-access+jwt".into());
        header.kid = Some(TEST_RS256_KID.into());
        let sign = |claims: &Value| jsonwebtoken::encode(&header, claims, &key).unwrap();
        let extractor =
            UserIdExtractor::from_inline_jwks(test_rs256_jwks_json(), Some(TEST_JWT_AUDIENCE))
                .unwrap();
        assert!(extractor.extract_principal(&sign(&valid)).await.is_ok());
        for field in ["exp", "nbf", "iat"] {
            let mut claims = valid.clone();
            claims[field] = serde_json::json!(if field == "exp" {
                now - 3600
            } else {
                now + 3600
            });
            assert!(extractor.extract_principal(&sign(&claims)).await.is_err());
        }
        let mut parts: Vec<String> = sign(&valid).split('.').map(str::to_string).collect();
        let first = if parts[2].starts_with('A') { "B" } else { "A" };
        parts[2].replace_range(0..1, first);
        assert!(extractor.extract_principal(&parts.join(".")).await.is_err());
        let mut doc: Value = serde_json::from_str(&test_rs256_jwks_json()).unwrap();
        doc["keys"][0]["trust_scope"] = serde_json::json!("organization");
        doc["keys"][0]["organization_id"] = serde_json::json!(Uuid::new_v4().to_string());
        let extractor =
            UserIdExtractor::from_inline_jwks(doc.to_string(), Some(TEST_JWT_AUDIENCE)).unwrap();
        let mut claims = valid;
        claims["org"] = serde_json::json!(Uuid::new_v4().to_string());
        assert!(extractor.extract_principal(&sign(&claims)).await.is_err());
    }

    async fn server_with_jwks(jwks: &str) -> (axum_test::TestServer, JwksFixtures) {
        let fixture = JwksFixtures::service().await;
        fixture.mock_jwks_ok(jwks).await;
        let config = ExtAuthzConfig {
            jwks_url: format!("{}/.well-known/jwks.json", fixture.base_url()),
            audience: TEST_JWT_AUDIENCE.to_string(),
            platform_issuer: TEST_PLATFORM_ISSUER.to_string(),
            poll_interval: Duration::from_secs(3600),
            negative_cache_ttl: Duration::from_secs(30),
        };
        let admission = Admission::fixture(
            Service::ExtAuthz,
            rate_admission::OperationPolicy::default(),
        );
        let state = Arc::new(AuthzState::with_admission(config, admission).expect("state"));
        let server = axum_test::TestServer::new(check_router(state)).expect("server");
        (server, fixture)
    }

    async fn state_with_jwks(
        jwks: &str,
        poll_interval: Duration,
    ) -> (Arc<AuthzState>, JwksFixtures) {
        let fixture = JwksFixtures::isolated_service().await;
        fixture.mock_jwks_ok(jwks).await;
        let config = ExtAuthzConfig {
            jwks_url: format!("{}/.well-known/jwks.json", fixture.base_url()),
            audience: TEST_JWT_AUDIENCE.to_string(),
            platform_issuer: TEST_PLATFORM_ISSUER.to_string(),
            poll_interval,
            negative_cache_ttl: Duration::from_secs(30),
        };
        let admission = Admission::fixture(
            Service::ExtAuthz,
            rate_admission::OperationPolicy::default(),
        );
        let state = Arc::new(AuthzState::with_admission(config, admission).expect("state"));
        (state, fixture)
    }

    #[tokio::test]
    #[serial]
    async fn strips_client_x_principal_and_recreates_iss_sub() {
        let user = Uuid::new_v4();
        let token = create_rs256_jwt_token(user);
        let (state, _jwks) =
            state_with_jwks(&test_rs256_jwks_json(), Duration::from_secs(3600)).await;
        let mut worker = state.as_ref().clone();
        worker.admission = Admission::fixture(
            Service::ExtAuthz,
            rate_admission::OperationPolicy {
                write_limit: 1,
                ..Default::default()
            },
        );
        let server = axum_test::TestServer::new(check_router(Arc::new(worker.clone()))).unwrap();

        let response = server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .add_header("x-principal-iss", "https://spoofed.example")
            .add_header("x-principal-sub", "00000000-0000-0000-0000-000000000000")
            .add_header("x-principal-org", "attacker-org")
            .await;

        response.assert_status(StatusCode::OK);
        assert_eq!(
            response.header("x-principal-iss").to_str().expect("iss"),
            ORGANIZATION_ISSUER
        );
        assert_eq!(
            response.header("x-principal-sub").to_str().expect("sub"),
            user.to_string()
        );
        assert!(response.maybe_header("x-principal-org").is_none());
        let limited = server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        limited.assert_status(StatusCode::TOO_MANY_REQUESTS);
        assert!(limited.maybe_header("retry-after").is_some());
        assert!(limited.maybe_header("x-principal-iss").is_none());
        assert!(limited.maybe_header("x-principal-sub").is_none());

        worker.admission = Admission::unavailable_fixture(Service::ExtAuthz);
        let down = axum_test::TestServer::new(check_router(Arc::new(worker))).unwrap();
        let refused = down
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        refused.assert_status(StatusCode::SERVICE_UNAVAILABLE);
        assert!(refused.maybe_header("x-principal-iss").is_none());
        assert!(refused.maybe_header("x-principal-sub").is_none());
        assert!(refused.maybe_header("retry-after").is_none());
    }

    #[tokio::test]
    #[serial]
    async fn denies_envoy_client_path_without_bearer() {
        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;
        for path in ["/deny-spoof", "//deny-spoof"] {
            let response = server
                .post(path)
                .add_header("x-principal-iss", "https://spoofed.example")
                .add_header("x-principal-sub", "00000000-0000-0000-0000-000000000000")
                .add_header("x-principal-org", "attacker-org")
                .await;
            response.assert_status(StatusCode::FORBIDDEN);
            assert!(response.maybe_header("x-principal-iss").is_none());
        }
    }

    #[tokio::test]
    async fn exact_browser_routes_refuse_when_browser_admission_is_not_configured() {
        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;
        server
            .get(browser::ACCOUNT_PATH)
            .await
            .assert_status(StatusCode::SERVICE_UNAVAILABLE);
        server
            .post(browser::CHALLENGE_PATH)
            .await
            .assert_status(StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    #[serial]
    async fn rejects_spoofed_x_principal_without_bearer() {
        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;
        let response = server
            .post("/")
            .add_header("x-principal-iss", TEST_PLATFORM_ISSUER)
            .add_header("x-principal-sub", Uuid::new_v4().to_string())
            .await;
        response.assert_status(StatusCode::FORBIDDEN);
        assert!(response.maybe_header("x-principal-iss").is_none());
        assert!(response.maybe_header("x-principal-sub").is_none());
    }

    #[tokio::test]
    #[serial]
    async fn rejects_bad_iss_or_revoked_kid() {
        let user = Uuid::new_v4();
        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;
        let bad_iss = create_rs256_jwt_token_with_issuer(user, "https://evil.example/iam");
        let denied = server
            .post("/")
            .add_header("authorization", format!("Bearer {bad_iss}"))
            .await;
        denied.assert_status(StatusCode::FORBIDDEN);

        let mut revoked = serde_json::from_str::<Value>(&test_rs256_jwks_json()).expect("jwks");
        revoked["keys"][0]["status"] = Value::String("revoked".into());
        let revoked_json = serde_json::to_string(&revoked).expect("json");
        let (revoked_server, _f) = server_with_jwks(&revoked_json).await;
        let ok_token = create_rs256_jwt_token(user);
        let revoked_resp = revoked_server
            .post("/")
            .add_header("authorization", format!("Bearer {ok_token}"))
            .await;
        revoked_resp.assert_status(StatusCode::FORBIDDEN);

        let pending = {
            let mut v = serde_json::from_str::<Value>(&test_rs256_jwks_json()).expect("jwks");
            v["keys"][0]["status"] = Value::String("pending".into());
            serde_json::to_string(&v).expect("json")
        };
        let (pending_server, _f) = server_with_jwks(&pending).await;
        let pending_resp = pending_server
            .post("/")
            .add_header(
                "authorization",
                format!("Bearer {}", create_rs256_jwt_token(user)),
            )
            .await;
        pending_resp.assert_status(StatusCode::FORBIDDEN);
        let _ = TEST_RS256_KID;
    }

    #[tokio::test]
    #[serial]
    async fn jwks_second_request_does_not_refetch() {
        let user = Uuid::new_v4();
        let token = create_rs256_jwt_token(user);
        let (server, jwks) = server_with_jwks(&test_rs256_jwks_json()).await;

        let first = server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        first.assert_status(StatusCode::OK);
        assert_eq!(
            first.header("x-envoy-auth-headers-to-remove"),
            "authorization,cookie,dpop"
        );
        server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await
            .assert_status(StatusCode::OK);

        let gets = jwks
            .fixture
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.url.path().contains("jwks"))
            .count();
        assert_eq!(gets, 1, "second Check must not refetch JWKS");
    }

    #[tokio::test]
    #[serial]
    async fn rejects_wrong_audience() {
        #[derive(serde::Serialize)]
        struct Claims {
            sub: String,
            iss: String,
            org: String,
            aud: String,
            exp: usize,
            iat: usize,
            jti: String,
        }
        let user = Uuid::new_v4();
        let claims = Claims {
            sub: user.to_string(),
            iss: ORGANIZATION_ISSUER.to_string(),
            org: ORGANIZATION.to_string(),
            aud: "https://wrong.audience.example".to_string(),
            exp: 4_102_444_800, // ~2100-01-01
            iat: 1_700_000_000,
            jti: Uuid::new_v4().to_string(),
        };
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.typ = Some("aiforall-access+jwt".into());
        header.kid = Some(TEST_RS256_KID.to_string());
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(
            rustycog::testing::http::jwt::test_rs256_private_pem().as_bytes(),
        )
        .expect("pem");
        let token = jsonwebtoken::encode(&header, &claims, &key).expect("encode");

        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;
        server
            .post("/")
            .add_header(
                "authorization",
                format!("Bearer {}", create_rs256_jwt_token(user)),
            )
            .await
            .assert_status(StatusCode::OK);
        let response = server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        response.assert_status(StatusCode::FORBIDDEN);
        assert!(response.maybe_header("x-principal-iss").is_none());
        assert!(response.maybe_header("x-principal-sub").is_none());
    }

    #[tokio::test]
    #[serial]
    async fn poll_revokes_kid_without_check_refetch() {
        let user = Uuid::new_v4();
        let token = create_rs256_jwt_token(user);
        let (state, jwks) = state_with_jwks(&test_rs256_jwks_json(), Duration::ZERO).await;
        let server = axum_test::TestServer::new(check_router(state.clone())).expect("server");

        server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await
            .assert_status(StatusCode::OK);

        let mut revoked = serde_json::from_str::<Value>(&test_rs256_jwks_json()).expect("jwks");
        revoked["keys"][0]["status"] = Value::String("revoked".into());
        let revoked_json = serde_json::to_string(&revoked).expect("json");
        jwks.fixture.reset().await;
        jwks.mock_jwks_ok(&revoked_json).await;

        // The bounded retry throttle does not reset snapshot freshness.
        tokio::time::sleep(Duration::from_millis(300)).await;
        state.poll_jwks_if_due().await;

        let gets_after_poll = jwks
            .fixture
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.url.path().contains("jwks"))
            .count();
        assert!(
            gets_after_poll >= 1,
            "poll must GET JWKS after reset; got {gets_after_poll}"
        );

        let denied = server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await;
        denied.assert_status(StatusCode::FORBIDDEN);

        let gets_after_check = jwks
            .fixture
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.url.path().contains("jwks"))
            .count();
        assert_eq!(
            gets_after_check, gets_after_poll,
            "Check after poll must not GET JWKS (known kid)"
        );
    }

    #[test]
    #[serial]
    fn from_env_requires_audience_and_configures_jwks_polling() {
        std::env::remove_var("EXT_AUTHZ_AUDIENCE");
        std::env::remove_var("EXT_AUTHZ_PLATFORM_ISSUER");
        std::env::remove_var("EXT_AUTHZ_LIVENESS_URL");
        std::env::remove_var("EXT_AUTHZ_LIVENESS_TOKEN_ENV");
        std::env::remove_var("EXT_AUTHZ_LIVENESS_TOKEN_HEADER");
        std::env::remove_var("EXT_AUTHZ_LIVENESS_TIMEOUT_MS");
        std::env::set_var("EXT_AUTHZ_JWKS_URL", "http://example/.well-known/jwks.json");
        let err = ExtAuthzConfig::from_env().expect_err("empty audience must fail-closed");
        assert!(
            err.contains("EXT_AUTHZ_AUDIENCE") || err.contains("fail-closed"),
            "{err}"
        );
        std::env::set_var("EXT_AUTHZ_AUDIENCE", "aiforall");
        let issuer_err =
            ExtAuthzConfig::from_env().expect_err("missing platform issuer must fail-closed");
        assert!(
            issuer_err.contains("EXT_AUTHZ_PLATFORM_ISSUER"),
            "{issuer_err}"
        );
        std::env::set_var("EXT_AUTHZ_PLATFORM_ISSUER", " https://iam.example/iam");
        assert!(ExtAuthzConfig::from_env().is_err());
        std::env::set_var("EXT_AUTHZ_PLATFORM_ISSUER", TEST_PLATFORM_ISSUER);
        std::env::remove_var("EXT_AUTHZ_JWKS_POLL_SECS");
        let config = ExtAuthzConfig::from_env().expect("default configuration");
        assert_eq!(config.poll_interval, Duration::from_secs(60));
        std::env::set_var("EXT_AUTHZ_JWKS_POLL_SECS", "2");
        let config = ExtAuthzConfig::from_env().expect("local configuration");
        assert_eq!(config.poll_interval, Duration::from_secs(2));
        std::env::remove_var("EXT_AUTHZ_JWKS_POLL_SECS");
        std::env::remove_var("EXT_AUTHZ_PLATFORM_ISSUER");
        std::env::remove_var("EXT_AUTHZ_AUDIENCE");
        std::env::remove_var("EXT_AUTHZ_JWKS_URL");
    }
}
