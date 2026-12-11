//! Envoy HTTP Check: 200 with recreated principal, 403 for rejection, or 503
//! when session liveness cannot be established.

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
use rustycog::http::UserIdExtractor;
use rustycog::permission::PrincipalPolicy;
use serde_json::Value;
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
        if let Some(browser) = BrowserEdge::from_env(fallback)? {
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
    /// Returns an error if the audience or JWKS cache configuration is invalid.
    pub fn new(config: ExtAuthzConfig) -> Result<Self, String> {
        if config.audience.trim().is_empty() {
            return Err("EXT_AUTHZ_AUDIENCE is required (fail-closed)".into());
        }
        let cache = JwksCache::new(
            config.jwks_url,
            config.poll_interval,
            config.negative_cache_ttl,
        )?;
        Ok(Self {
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
        _ => Err(StatusCode::SERVICE_UNAVAILABLE),
    };
    let mut response = result.unwrap_or_else(IntoResponse::into_response);
    browser::response_policy(&mut response);
    response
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
                if !body.is_empty() {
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
                    )
                    .await
                {
                    Ok((session, from_replica)) => {
                        source = if from_replica {
                            LivenessSource::Replica
                        } else {
                            LivenessSource::Authority
                        };
                        let (status, mut headers) =
                            allow(&session.issuer, &session.user_id.to_string());
                        if status == StatusCode::OK {
                            if uri.path() == browser::ACCOUNT_PATH {
                                headers.insert(
                                    ADMITTED_BROWSER_SESSION,
                                    HeaderValue::from_static("verified"),
                                );
                            }
                            headers.insert(
                                "x-envoy-auth-headers-to-remove",
                                HeaderValue::from_static("cookie,dpop,authorization"),
                            );
                        }
                        (status, headers)
                    }
                    Err(StatusCode::SERVICE_UNAVAILABLE) => {
                        unavailable("browser admission unavailable")
                    }
                    Err(_) => deny("browser proof rejected"),
                };
            }
        }
        decide(&state, incoming, &body).await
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

async fn decide(state: &AuthzState, incoming: HeaderMap, body: &Bytes) -> (StatusCode, HeaderMap) {
    let mut headers = incoming;
    merge_check_body_headers(&mut headers, body);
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
    allow(&verified.principal.iss, &verified.principal.sub.to_string())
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
    let mut extractor = UserIdExtractor::from_inline_jwks(doc, Some(state.audience.as_str()))
        .map_err(|error| format!("JWKS rejected: {error}"))?;
    if !state.platform_issuer.is_empty() {
        let policy = PrincipalPolicy::new(state.platform_issuer.clone(), false)
            .map_err(|error| format!("platform policy rejected: {error}"))?;
        extractor = extractor
            .with_principal_policy(policy)
            .map_err(|error| format!("platform policy rejected: {error}"))?;
    }
    Ok(extractor)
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

fn merge_check_body_headers(headers: &mut HeaderMap, body: &Bytes) {
    if body.is_empty() {
        return;
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return;
    };
    let Some(map) = value
        .pointer("/attributes/request/http/headers")
        .and_then(Value::as_object)
    else {
        return;
    };
    for (key, val) in map {
        if key.to_ascii_lowercase().starts_with("x-principal-") {
            continue;
        }
        if headers.keys().any(|k| k.as_str().eq_ignore_ascii_case(key)) {
            continue;
        }
        if let Some(s) = val.as_str() {
            if let (Ok(name), Ok(hv)) = (
                HeaderName::from_bytes(key.as_bytes()),
                HeaderValue::from_str(s),
            ) {
                headers.insert(name, hv);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwks_fixtures::JwksFixtures;
    use rustycog::testing::http::jwt::{
        test_rs256_jwks_json as legacy_test_jwks, Rs256TokenOptions, TEST_JWT_AUDIENCE,
        TEST_PLATFORM_ISSUER, TEST_RS256_KID,
    };
    use serial_test::serial;
    use std::time::Duration;
    use uuid::Uuid;

    const ORGANIZATION: &str = "d710db5b-4b24-4989-bc0c-54da9bcd8441";
    const ORGANIZATION_ISSUER: &str =
        "https://issuer.example/org/d710db5b-4b24-4989-bc0c-54da9bcd8441";

    fn create_rs256_jwt_token(user: Uuid) -> String {
        create_rs256_jwt_token_with_options(user, Rs256TokenOptions::default())
    }

    fn create_rs256_jwt_token_with_options(user: Uuid, options: Rs256TokenOptions<'_>) -> String {
        let token = rustycog::testing::http::jwt::create_rs256_jwt_token_with_options(
            user,
            Rs256TokenOptions {
                iss: Some(options.iss.unwrap_or(ORGANIZATION_ISSUER)),
                ..options
            },
        );
        use base64::Engine;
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
            ..ExtAuthzConfig::default()
        };
        let state = Arc::new(AuthzState::new(config).expect("state"));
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
            ..ExtAuthzConfig::default()
        };
        let state = Arc::new(AuthzState::new(config).expect("state"));
        (state, fixture)
    }

    #[tokio::test]
    #[serial]
    async fn strips_client_x_principal_and_recreates_iss_sub() {
        let user = Uuid::new_v4();
        let token = create_rs256_jwt_token(user);
        let (server, _jwks) = server_with_jwks(&test_rs256_jwks_json()).await;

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
        let bad_iss = create_rs256_jwt_token_with_options(
            user,
            Rs256TokenOptions {
                iss: Some("https://evil.example/iam"),
                ..Rs256TokenOptions::default()
            },
        );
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

        server
            .post("/")
            .add_header("authorization", format!("Bearer {token}"))
            .await
            .assert_status(StatusCode::OK);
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
    async fn cached_platform_key_is_retired_without_platform_or_browser_configuration() {
        let token = rustycog::testing::http::jwt::create_rs256_jwt_token(Uuid::new_v4());
        for status in ["pending", "active", "retiring", "revoked"] {
            let mut jwks: Value = serde_json::from_str(&legacy_test_jwks()).unwrap();
            jwks["keys"][0]["status"] = status.into();
            jwks["keys"][0]["trust_scope"] = "platform".into();
            jwks["keys"][0]["organization_id"] = Value::Null;
            let fixture = JwksFixtures::isolated_service().await;
            fixture.mock_jwks_ok(&jwks.to_string()).await;
            let state = AuthzState::new(ExtAuthzConfig {
                jwks_url: format!("{}/.well-known/jwks.json", fixture.base_url()),
                audience: TEST_JWT_AUDIENCE.into(),
                poll_interval: Duration::from_secs(3600),
                ..ExtAuthzConfig::default()
            })
            .unwrap()
            .with_kid_status(TEST_RS256_KID, KeyStatus::Active);
            state.cache.document_for_kid(TEST_RS256_KID).await.unwrap();
            assert_eq!(
                state.cache.status_for_kid(TEST_RS256_KID),
                Some(KeyStatus::PlatformUserRetired)
            );
            let server = axum_test::TestServer::new(check_router(Arc::new(state))).unwrap();
            for _ in 0..2 {
                let response = server
                    .get("/hive/api/organizations")
                    .add_header("authorization", format!("Bearer {token}"))
                    .add_header("x-principal-sub", Uuid::new_v4().to_string())
                    .await;
                response.assert_status(StatusCode::FORBIDDEN);
                assert!(response.maybe_header("x-principal-iss").is_none());
                assert!(response.maybe_header("x-principal-sub").is_none());
            }
            assert_eq!(
                fixture
                    .fixture
                    .server()
                    .received_requests()
                    .await
                    .unwrap()
                    .len(),
                1
            );
        }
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
        std::env::remove_var("EXT_AUTHZ_JWKS_POLL_SECS");
        let config = ExtAuthzConfig::from_env().expect("default configuration");
        assert_eq!(config.poll_interval, Duration::from_secs(60));
        std::env::set_var("EXT_AUTHZ_JWKS_POLL_SECS", "2");
        let config = ExtAuthzConfig::from_env().expect("local configuration");
        assert_eq!(config.poll_interval, Duration::from_secs(2));
        std::env::remove_var("EXT_AUTHZ_JWKS_POLL_SECS");
        std::env::remove_var("EXT_AUTHZ_AUDIENCE");
        std::env::remove_var("EXT_AUTHZ_JWKS_URL");
    }
}
