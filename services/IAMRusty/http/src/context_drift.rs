//! Layer-B privileged session context-drift detection (STORY-040.06 E2 / ADR 0511 Pillar 7.2).
//!
//! Tracks the last observed network ASN and TLS JA4 client-hello fingerprint per
//! privileged session ID in a bounded in-memory ring. When a privileged session
//! exhibits abrupt ASN or JA4 drift across requests, emits a structured security
//! telemetry event and instructs the caller to require fresh step-up verification.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, PoisonError,
};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

/// Monotonic Prometheus counter backing `oodhive_iam_context_drift_step_up_total`
/// (referenced by `ops/deploy/security/ids/tpm-controlplane-gate.yaml`).
static CONTEXT_DRIFT_STEP_UP_TOTAL: AtomicU64 = AtomicU64::new(0);

/// Current total of mid-session privileged ASN/JA4 drift detections in this process.
#[must_use]
pub fn context_drift_step_up_total() -> u64 {
    CONTEXT_DRIFT_STEP_UP_TOTAL.load(Ordering::Relaxed)
}

/// Render the Prometheus text exposition sample for `oodhive_iam_context_drift_step_up_total`.
#[must_use]
pub fn render_prometheus_metrics() -> String {
    format!(
        "# HELP oodhive_iam_context_drift_step_up_total Total privileged IAM sessions flagged for mid-session ASN/JA4 context drift.\n\
         # TYPE oodhive_iam_context_drift_step_up_total counter\n\
         oodhive_iam_context_drift_step_up_total {}\n",
        context_drift_step_up_total()
    )
}

/// Trusted gateway header carrying the client Autonomous System Number.
pub const CLIENT_ASN_HEADER: &str = "x-oodhive-client-asn";
/// Trusted gateway header carrying the TLS JA4 `ClientHello` fingerprint.
pub const CLIENT_JA4_HEADER: &str = "x-oodhive-client-ja4";

const DEFAULT_MAX_SESSIONS: usize = 8192;
const DEFAULT_DRIFT_WINDOW: Duration = Duration::from_mins(15);

/// Observed network and TLS client context attached by the edge gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionContextObservation {
    pub asn: Option<String>,
    pub ja4: Option<String>,
}

impl SessionContextObservation {
    /// Extract validated ASN and JA4 context headers from a gateway-forwarded request.
    #[must_use]
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let asn = sanitize_header(headers, CLIENT_ASN_HEADER, 32);
        let ja4 = sanitize_header(headers, CLIENT_JA4_HEADER, 64);
        Self { asn, ja4 }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.asn.is_none() && self.ja4.is_none()
    }
}

fn sanitize_header(headers: &HeaderMap, name: &str, max_len: usize) -> Option<String> {
    let raw = headers.get(name)?.to_str().ok()?.trim();
    if raw.is_empty()
        || raw.len() > max_len
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(raw.to_owned())
}

/// Specific reason a privileged session context drifted mid-session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftReason {
    AsnChanged,
    Ja4Changed,
    AsnAndJa4Changed,
}

impl DriftReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AsnChanged => "asn_changed",
            Self::Ja4Changed => "ja4_changed",
            Self::AsnAndJa4Changed => "asn_and_ja4_changed",
        }
    }
}

/// Outcome of evaluating an observed privileged session context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftVerdict {
    /// Context matches prior observation (or establishes initial baseline).
    Consistent,
    /// Context changed abruptly within the active drift window; force step-up.
    RequireStepUp(DriftReason),
}

struct RecordedContext {
    asn: Option<String>,
    ja4: Option<String>,
    observed_at: Instant,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, RecordedContext>,
    order: VecDeque<String>,
}

/// Bounded in-memory context drift detector for privileged IAM sessions.
pub struct ContextDriftDetector {
    max_sessions: usize,
    window: Duration,
    state: Mutex<State>,
}

impl ContextDriftDetector {
    #[must_use]
    pub fn new(max_sessions: usize, window: Duration) -> Self {
        Self {
            max_sessions: max_sessions.max(1),
            window,
            state: Mutex::new(State::default()),
        }
    }

    /// Evaluate an observation for `session_key` (never raw cookie bytes; use a digest).
    #[must_use]
    pub fn evaluate(
        &self,
        session_key: &str,
        observation: &SessionContextObservation,
        now: Instant,
    ) -> DriftVerdict {
        if session_key.is_empty() || observation.is_empty() {
            return DriftVerdict::Consistent;
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let verdict = match state.entries.get(session_key) {
            Some(previous)
                if now.saturating_duration_since(previous.observed_at) <= self.window =>
            {
                let asn_drift = previous
                    .asn
                    .as_deref()
                    .zip(observation.asn.as_deref())
                    .is_some_and(|(old, new)| old != new);
                let ja4_drift = previous
                    .ja4
                    .as_deref()
                    .zip(observation.ja4.as_deref())
                    .is_some_and(|(old, new)| old != new);
                match (asn_drift, ja4_drift) {
                    (true, true) => DriftVerdict::RequireStepUp(DriftReason::AsnAndJa4Changed),
                    (true, false) => DriftVerdict::RequireStepUp(DriftReason::AsnChanged),
                    (false, true) => DriftVerdict::RequireStepUp(DriftReason::Ja4Changed),
                    (false, false) => DriftVerdict::Consistent,
                }
            }
            _ => DriftVerdict::Consistent,
        };
        if let DriftVerdict::RequireStepUp(reason) = verdict {
            let total = CONTEXT_DRIFT_STEP_UP_TOTAL.fetch_add(1, Ordering::Relaxed) + 1;
            tracing::warn!(
                event = "context_drift_detected",
                metric = "oodhive_iam_context_drift_step_up_total",
                oodhive_iam_context_drift_step_up_total = total,
                severity = "P1",
                reason = reason.as_str(),
                "Privileged session context drifted mid-session; requiring step-up re-verification"
            );
        }
        Self::record(&mut state, self.max_sessions, session_key, observation, now);
        drop(state);
        verdict
    }

    fn record(
        state: &mut State,
        max_sessions: usize,
        session_key: &str,
        observation: &SessionContextObservation,
        now: Instant,
    ) {
        if !state.entries.contains_key(session_key) {
            while state.entries.len() >= max_sessions {
                if let Some(evicted) = state.order.pop_front() {
                    state.entries.remove(&evicted);
                } else {
                    break;
                }
            }
            state.order.push_back(session_key.to_owned());
        }
        let merged = state.entries.get(session_key).map_or_else(
            || RecordedContext {
                asn: observation.asn.clone(),
                ja4: observation.ja4.clone(),
                observed_at: now,
            },
            |prev| RecordedContext {
                asn: observation.asn.clone().or_else(|| prev.asn.clone()),
                ja4: observation.ja4.clone().or_else(|| prev.ja4.clone()),
                observed_at: now,
            },
        );
        state.entries.insert(session_key.to_owned(), merged);
    }

    /// Remove a terminated session's context baseline.
    pub fn forget(&self, session_key: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.entries.remove(session_key).is_some() {
            state.order.retain(|existing| existing != session_key);
        }
        drop(state);
    }
}

impl Default for ContextDriftDetector {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SESSIONS, DEFAULT_DRIFT_WINDOW)
    }
}

/// Alert-only middleware that observes ASN/JA4 drift per browser session digest
/// without locking out legitimate mobile/VPN network transitions.
///
/// Only trusts `x-oodhive-client-asn` / `x-oodhive-client-ja4` from a verified
/// `envoy-mesh` TLS peer so untrusted callers cannot poison session baselines.
pub async fn observe_request_context(
    axum::extract::State(detector): axum::extract::State<std::sync::Arc<ContextDriftDetector>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let from_gateway = request
        .extensions()
        .get::<std::sync::Arc<rustycog::http::PeerWorkloadIdentity>>()
        .is_some_and(|id| {
            id.dns_sans()
                .iter()
                .any(|san| san.eq_ignore_ascii_case("envoy-mesh"))
        });
    observe_with_peer(&detector, from_gateway, request.headers());
    next.run(request).await
}

fn observe_with_peer(
    detector: &ContextDriftDetector,
    from_gateway: bool,
    headers: &axum::http::HeaderMap,
) {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};

    if !from_gateway {
        return;
    }
    let observation = SessionContextObservation::from_headers(headers);
    if observation.is_empty() {
        return;
    }
    if let Some(session_key) = headers
        .get("x-principal-sub")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
        .map(|sub| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(sub.as_bytes()))
        })
    {
        let _ = detector.evaluate(&session_key, &observation, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ContextDriftDetector, DriftReason, DriftVerdict, SessionContextObservation,
        CLIENT_ASN_HEADER, CLIENT_JA4_HEADER,
    };
    use axum::http::{HeaderMap, HeaderValue};
    use std::time::{Duration, Instant};

    #[test]
    fn detects_asn_and_ja4_drift_within_window_and_expires_after_window() {
        let detector = ContextDriftDetector::new(4, Duration::from_secs(60));
        let t0 = Instant::now();
        let baseline = SessionContextObservation {
            asn: Some("AS15169".into()),
            ja4: Some("t13d1516h2_8daaf6152771_b186095e22b6".into()),
        };
        assert_eq!(
            detector.evaluate("sess-1", &baseline, t0),
            DriftVerdict::Consistent
        );
        assert_eq!(
            detector.evaluate("sess-1", &baseline, t0 + Duration::from_secs(10)),
            DriftVerdict::Consistent
        );

        let asn_shift = SessionContextObservation {
            asn: Some("AS64512".into()),
            ja4: baseline.ja4.clone(),
        };
        assert_eq!(
            detector.evaluate("sess-1", &asn_shift, t0 + Duration::from_secs(20)),
            DriftVerdict::RequireStepUp(DriftReason::AsnChanged)
        );
        assert!(super::context_drift_step_up_total() >= 1);
        assert!(
            super::render_prometheus_metrics().contains("oodhive_iam_context_drift_step_up_total")
        );

        let ja4_shift = SessionContextObservation {
            asn: Some("AS64512".into()),
            ja4: Some("t13d190900_9dc949149365_97f8aa674fd9".into()),
        };
        assert_eq!(
            detector.evaluate("sess-1", &ja4_shift, t0 + Duration::from_secs(25)),
            DriftVerdict::RequireStepUp(DriftReason::Ja4Changed)
        );

        let both_shift = SessionContextObservation {
            asn: Some("AS99999".into()),
            ja4: Some("t12d010100_000000000000_111111111111".into()),
        };
        assert_eq!(
            detector.evaluate("sess-1", &both_shift, t0 + Duration::from_secs(30)),
            DriftVerdict::RequireStepUp(DriftReason::AsnAndJa4Changed)
        );

        // After the window elapses, a fresh context establishes a clean baseline.
        assert_eq!(
            detector.evaluate("sess-1", &baseline, t0 + Duration::from_secs(120)),
            DriftVerdict::Consistent
        );
        detector.forget("sess-1");
        assert!(detector.state.lock().expect("lock").order.is_empty());
        assert_eq!(
            detector.evaluate("sess-1", &asn_shift, t0 + Duration::from_secs(121)),
            DriftVerdict::Consistent
        );
    }

    #[test]
    fn header_extraction_sanitizes_control_chars_and_bounds_capacity() {
        let mut headers = HeaderMap::new();
        headers.insert(CLIENT_ASN_HEADER, HeaderValue::from_static("AS13335"));
        headers.insert(
            CLIENT_JA4_HEADER,
            HeaderValue::from_static("bad value with spaces"),
        );
        let obs = SessionContextObservation::from_headers(&headers);
        assert_eq!(obs.asn.as_deref(), Some("AS13335"));
        assert_eq!(obs.ja4, None);

        let detector = ContextDriftDetector::new(2, Duration::from_secs(60));
        let now = Instant::now();
        for idx in 0..5 {
            assert_eq!(
                detector.evaluate(&format!("s-{idx}"), &obs, now),
                DriftVerdict::Consistent
            );
        }
    }

    #[tokio::test]
    async fn middleware_observes_only_verified_gateway_peers() {
        use axum::{body::Body, http::Request, middleware, routing::get, Router};
        use std::sync::Arc;
        use tower::ServiceExt;

        let detector = Arc::new(ContextDriftDetector::default());
        let app =
            Router::new()
                .route("/", get(|| async { "ok" }))
                .layer(middleware::from_fn_with_state(
                    detector.clone(),
                    super::observe_request_context,
                ));
        let req = Request::get("/")
            .header(CLIENT_ASN_HEADER, "AS13335")
            .header("x-principal-sub", "user-123")
            .body(Body::empty())
            .expect("req");
        let resp = app.clone().oneshot(req).await.expect("resp");
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert!(detector.state.lock().expect("lock").entries.is_empty());

        let mut headers = HeaderMap::new();
        headers.insert(CLIENT_ASN_HEADER, HeaderValue::from_static("AS13335"));
        headers.insert("x-principal-sub", HeaderValue::from_static("user-123"));
        super::observe_with_peer(&detector, false, &headers);
        assert!(detector.state.lock().expect("lock").entries.is_empty());

        super::observe_with_peer(&detector, true, &headers);
        assert_eq!(detector.state.lock().expect("lock").entries.len(), 1);
    }
}
