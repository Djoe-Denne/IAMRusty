//! Shared Layer-D inert HTTP Honey-Token tripwire routes (ADR 0511 Pillar 7.4).
//!
//! Never called by any legitimate code path. Any request emits a structured P0
//! alert with verified `envoy-mesh` peer identity (never trusting spoofed
//! `x-principal-sub` from direct callers) and returns `403 Forbidden`.

use std::sync::Arc;

use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode},
    routing::any,
    Router,
};

pub const HONEY_ADMIN_EXPORT_PATH: &str = "/_internal/admin/emergency-export";
pub const HONEY_KEY_DUMP_PATH: &str = "/_internal/keys/master-dump";

/// Build the inert decoy router mounted alongside service routes.
pub fn router() -> Router {
    Router::new()
        .route(HONEY_ADMIN_EXPORT_PATH, any(trip_honey_route))
        .route(HONEY_KEY_DUMP_PATH, any(trip_honey_route))
}

async fn trip_honey_route(request: Request) -> StatusCode {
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
        let server = TestServer::new(router()).expect("server");
        for path in [HONEY_ADMIN_EXPORT_PATH, HONEY_KEY_DUMP_PATH] {
            let resp = server
                .get(path)
                .add_header("x-principal-sub", "00000000-0000-0000-0000-000000000001")
                .await;
            resp.assert_status(StatusCode::FORBIDDEN);
        }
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
