//! Layer-D Active Deception HTTP Honey-Token tripwires (STORY-040.06 E4 / ADR 0511 Pillar 7.4).
//!
//! Inert decoy internal endpoints never called by any legitimate oodhive code path.
//! A single request fires a 100%-confidence P0 security telemetry event, invokes
//! the optional credential quarantine hook, and returns `403 Forbidden`.

use std::sync::Arc;

use axum::{
    extract::{Extension, Request},
    http::StatusCode,
    routing::any,
    Router,
};

/// Unreferenced decoy internal routes planted solely for zero-false-positive breach detection.
pub const HONEY_ADMIN_EXPORT_PATH: &str = "/_internal/admin/emergency-export";
pub const HONEY_KEY_DUMP_PATH: &str = "/_internal/keys/master-dump";

/// Alert payload passed to automated quarantine hooks on a Honey-Token hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoneyTriggerEvent {
    pub decoy_route: String,
    pub method: String,
    pub peer_sans: Vec<String>,
    pub principal_sub: Option<String>,
}

/// Pluggable quarantine callback invoked immediately when any Honey-Token is touched.
pub trait HoneyQuarantineHook: Send + Sync {
    fn on_honey_trigger(&self, event: HoneyTriggerEvent);
}

/// Default fail-alerting hook emitted when no service-specific revocation hook is injected.
///
/// Logs a structured P0 audit event with the verified peer identity (never trusting
/// unauthenticated `x-principal-sub`) so WORM/SIEM pipelines can trigger immediate paging
/// and automated certificate/session revocation.
pub struct DefaultQuarantineHook;

impl HoneyQuarantineHook for DefaultQuarantineHook {
    fn on_honey_trigger(&self, event: HoneyTriggerEvent) {
        tracing::error!(
            event = "honey_token_quarantine_requested",
            severity = "P0",
            decoy_route = %event.decoy_route,
            method = %event.method,
            peer_sans = ?event.peer_sans,
            principal_sub = ?event.principal_sub,
            "Honey-Token quarantine hook fired; revoke offending workload certificate or session"
        );
    }
}

/// Build the inert decoy router mounted alongside service routes.
pub fn router(hook: Option<Arc<dyn HoneyQuarantineHook>>) -> Router {
    Router::new()
        .route(HONEY_ADMIN_EXPORT_PATH, any(trip_honey_route))
        .route(HONEY_KEY_DUMP_PATH, any(trip_honey_route))
        .layer(Extension(hook))
}

async fn trip_honey_route(
    Extension(hook): Extension<Option<Arc<dyn HoneyQuarantineHook>>>,
    request: Request,
) -> StatusCode {
    let decoy_route = request.uri().path().to_owned();
    let method = request.method().as_str().to_owned();
    let peer_sans = request
        .extensions()
        .get::<Arc<rustycog::http::PeerWorkloadIdentity>>()
        .map(|id| id.dns_sans().to_vec())
        .unwrap_or_default();
    let principal_sub = verified_gateway_principal(&peer_sans, request.headers());

    tracing::error!(
        event = "honey_token_triggered",
        severity = "P0",
        confidence = "100pct",
        decoy_route = %decoy_route,
        method = %method,
        peer_sans = ?peer_sans,
        principal_sub = ?principal_sub,
        "Inert HTTP Honey-Token accessed; triggering immediate P0 alert and quarantine"
    );

    if let Some(hook) = hook {
        hook.on_honey_trigger(HoneyTriggerEvent {
            decoy_route,
            method,
            peer_sans,
            principal_sub,
        });
    }
    StatusCode::FORBIDDEN
}

fn verified_gateway_principal(
    peer_sans: &[String],
    headers: &axum::http::HeaderMap,
) -> Option<String> {
    if !peer_sans
        .iter()
        .any(|san| san.eq_ignore_ascii_case("envoy-mesh"))
    {
        return None;
    }
    headers
        .get("x-principal-sub")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{
        router, HoneyQuarantineHook, HoneyTriggerEvent, HONEY_ADMIN_EXPORT_PATH,
        HONEY_KEY_DUMP_PATH,
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    #[derive(Default)]
    struct RecordingHook {
        events: Mutex<Vec<HoneyTriggerEvent>>,
    }

    impl HoneyQuarantineHook for RecordingHook {
        fn on_honey_trigger(&self, event: HoneyTriggerEvent) {
            self.events.lock().expect("lock").push(event);
        }
    }

    #[tokio::test]
    async fn decoy_routes_fire_p0_quarantine_and_return_forbidden() {
        let hook = Arc::new(RecordingHook::default());
        let app = router(Some(hook.clone()));

        // Normal route does not exist on decoy router and triggers zero alerts.
        let benign = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).expect("req"))
            .await
            .expect("resp");
        assert_eq!(benign.status(), StatusCode::NOT_FOUND);
        assert!(hook.events.lock().expect("lock").is_empty());

        for (method, path) in [
            ("GET", HONEY_ADMIN_EXPORT_PATH),
            ("POST", HONEY_KEY_DUMP_PATH),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header("x-principal-sub", "00000000-0000-0000-0000-000000000001")
                .body(Body::empty())
                .expect("req");
            let resp = app.clone().oneshot(req).await.expect("resp");
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }

        let events = hook.events.lock().expect("lock");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].decoy_route, HONEY_ADMIN_EXPORT_PATH);
        assert_eq!(events[0].method, "GET");
        // Unverified direct requests must never trust spoofed x-principal-sub.
        assert_eq!(events[0].principal_sub, None);
        assert_eq!(events[1].decoy_route, HONEY_KEY_DUMP_PATH);
        assert_eq!(events[1].method, "POST");
        assert_eq!(events[1].principal_sub, None);

        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "x-principal-sub",
            "00000000-0000-0000-0000-000000000001".parse().unwrap(),
        );
        assert_eq!(
            super::verified_gateway_principal(&["other-service".into()], &headers),
            None
        );
        assert_eq!(
            super::verified_gateway_principal(&["envoy-mesh".into()], &headers).as_deref(),
            Some("00000000-0000-0000-0000-000000000001")
        );
        super::DefaultQuarantineHook.on_honey_trigger(events[0].clone());
    }
}
