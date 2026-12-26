//! Shared Layer-D inert HTTP Honey-Token tripwire routes (ADR 0511 Pillar 7.4).
//!
//! Never called by any legitimate code path. Any request emits a structured P0
//! alert with verified `envoy-mesh` peer identity (never trusting spoofed
//! `x-principal-sub` from direct callers) and returns `403 Forbidden`.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode},
    routing::any,
    Router,
};

pub const HONEY_ADMIN_EXPORT_PATH: &str = "/_internal/admin/emergency-export";
pub const HONEY_KEY_DUMP_PATH: &str = "/_internal/keys/master-dump";

/// Monotonic Prometheus counter backing `oodhive_http_honey_route_hits_total`
/// (referenced by `ops/deploy/security/ids/honey-tokens.yaml`).
static HONEY_ROUTE_HITS: AtomicU64 = AtomicU64::new(0);

/// Current total of Layer-D HTTP Honey-Token hits in this process.
#[must_use]
pub fn honey_route_hits_total() -> u64 {
    HONEY_ROUTE_HITS.load(Ordering::Relaxed)
}

/// Render the Prometheus text exposition sample for `oodhive_http_honey_route_hits_total`.
#[must_use]
pub fn render_prometheus_metrics() -> String {
    format!(
        "# HELP oodhive_http_honey_route_hits_total Total hits on inert Layer-D HTTP honey-token routes.\n\
         # TYPE oodhive_http_honey_route_hits_total counter\n\
         oodhive_http_honey_route_hits_total {}\n",
        honey_route_hits_total()
    )
}

/// Build the inert decoy router mounted alongside service routes.
pub fn router() -> Router {
    Router::new()
        .route(HONEY_ADMIN_EXPORT_PATH, any(trip_honey_route))
        .route(HONEY_KEY_DUMP_PATH, any(trip_honey_route))
}

async fn trip_honey_route(request: Request) -> StatusCode {
    let hits = HONEY_ROUTE_HITS.fetch_add(1, Ordering::Relaxed) + 1;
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
        metric = "oodhive_http_honey_route_hits_total",
        oodhive_http_honey_route_hits_total = hits,
        severity = "P0",
        confidence = "100pct",
        decoy_route = %decoy_route,
        method = %method,
        peer_sans = ?peer_sans,
        principal_sub = ?principal_sub,
        "Inert HTTP Honey-Token accessed; triggering immediate P0 alert and quarantine request"
    );
    StatusCode::FORBIDDEN
}

fn verified_gateway_principal(peer_sans: &[String], headers: &HeaderMap) -> Option<String> {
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
    use super::{router, HONEY_ADMIN_EXPORT_PATH, HONEY_KEY_DUMP_PATH};
    use axum::http::StatusCode;
    use axum_test::TestServer;

    #[tokio::test]
    async fn decoy_routes_return_forbidden_and_ignore_unverified_principal() {
        let before = super::honey_route_hits_total();
        let server = TestServer::new(router()).expect("server");
        for path in [HONEY_ADMIN_EXPORT_PATH, HONEY_KEY_DUMP_PATH] {
            let resp = server
                .get(path)
                .add_header("x-principal-sub", "00000000-0000-0000-0000-000000000001")
                .await;
            resp.assert_status(StatusCode::FORBIDDEN);
        }
        assert!(super::honey_route_hits_total() >= before + 2);
        assert!(super::render_prometheus_metrics().contains("oodhive_http_honey_route_hits_total"));
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "x-principal-sub",
            "00000000-0000-0000-0000-000000000001".parse().unwrap(),
        );
        assert_eq!(
            super::verified_gateway_principal(&["other".into()], &headers),
            None
        );
        assert_eq!(
            super::verified_gateway_principal(&["envoy-mesh".into()], &headers).as_deref(),
            Some("00000000-0000-0000-0000-000000000001")
        );
    }
}
