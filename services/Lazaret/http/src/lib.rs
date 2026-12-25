//! HTTP routes for Lazaret: health plus workload enroll/session (no IAM middleware).

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Extension, Request};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use lazaret_application::{IdentityService, InvokeService};
use lazaret_configuration::ServerConfig;
use lazaret_domain::{EnrollmentNonceRegistrar, VerifiedClientCertificate};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::http::{AppState, PeerClientCertificate, PeerSanGuard, RouteBuilder};

mod error;
mod handlers;
mod invoke;
mod runtime;

/// Bounded-context path for standalone and monolith embedding.
pub const SERVICE_PREFIX: &str = "/lazaret";
/// Default TLS client DNS SAN allowed to register single-use enrollment nonces.
pub const DEFAULT_OPERATOR_PEER_SAN: &str = "apparatus-operator";
/// Internal path for single-use enrollment nonce registration (`apparatus-operator` -> Lazaret).
pub const INTERNAL_ENROLLMENT_NONCES_PATH: &str = "/internal/enrollment-nonces";

fn is_session_path(path: &str) -> bool {
    let relative = path.strip_prefix(SERVICE_PREFIX).unwrap_or(path);
    matches!(
        relative,
        "/session" | "/runtime/invoke" | "/runtime/accept" | "/runtime/effects/invoke"
    )
}

/// Map rustycog's accepted peer cert onto Lazaret's typed extension.
///
/// rustycog attaches [`PeerClientCertificate`] when `tls_client_ca_path` is set
/// (handshake leaf only). Fail-closed: never copy `X-SSL-Client-Cert` or other
/// TLS terminator headers into [`PeerClientCertificate`] or
/// [`VerifiedClientCertificate`].
///
/// Tests may still inject [`VerifiedClientCertificate`] via `extensions_mut`;
/// do not overwrite an existing value (T3/T10 in-process). Mapping runs only
/// for workload-session/runtime admission paths, with or without the prefix.
async fn map_peer_client_certificate(mut req: Request, next: Next) -> Response {
    if is_session_path(req.uri().path())
        && req
            .extensions()
            .get::<VerifiedClientCertificate>()
            .is_none()
    {
        if let Some(PeerClientCertificate { der }) =
            req.extensions_mut().remove::<PeerClientCertificate>()
        {
            req.extensions_mut()
                .insert(VerifiedClientCertificate::from_der(der));
        }
    }
    next.run(req).await
}

/// Unprefixed router (`/health`, `/enroll`, `/session`). Nested under [`SERVICE_PREFIX`] by the monolith.
pub fn create_router(
    state: AppState,
    identity: Arc<IdentityService>,
    invoke: Arc<InvokeService>,
) -> Router {
    RouteBuilder::new(state)
        .health_check()
        .post("/enroll", handlers::enroll)
        .post("/session", handlers::session)
        .post("/invoke", invoke::invoke)
        .into_router()
        .layer(Extension(identity))
        .layer(Extension(invoke))
        .layer(axum::middleware::from_fn(map_peer_client_certificate))
        .merge(readiness::honey::router())
}

/// Composition-root seam. A configured runtime deployment must attach the
/// guarded service before serving; no request header/body can select this mode.
pub fn with_runtime_session(
    router: Router,
    service: Arc<lazaret_application::runtime::RuntimeSessionService>,
) -> Router {
    router.layer(Extension(service))
}

/// Attach `POST /internal/enrollment-nonces` guarded by exact short-lived mTLS peer SAN.
///
/// Rejects empty policies and `envoy-mesh` fail-closed so the ingress gateway can never
/// mint operator enrollment nonces.
pub fn with_operator_nonces(
    router: Router,
    nonces: Arc<dyn EnrollmentNonceRegistrar>,
    allowed_operator_san: &str,
) -> Router {
    let trimmed = allowed_operator_san.trim();
    let guard = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("envoy-mesh") {
        PeerSanGuard::new(&[])
    } else {
        PeerSanGuard::new(&[trimmed])
    };
    let internal = Router::new()
        .route(
            INTERNAL_ENROLLMENT_NONCES_PATH,
            post(handlers::register_enrollment_nonce)
                .layer(DefaultBodyLimit::max(1024))
                .route_layer(guard),
        )
        .layer(Extension(nonces));
    router.merge(internal)
}

/// Nest `inner` under [`SERVICE_PREFIX`] once.
fn nest_under_service_prefix(inner: Router) -> Router {
    Router::new().nest(SERVICE_PREFIX, inner)
}

/// Router nested under [`SERVICE_PREFIX`], with `GET /ready`.
pub fn create_prefixed_router(
    state: AppState,
    probe: Arc<ReadinessProbe>,
    identity: Arc<IdentityService>,
    invoke: Arc<InvokeService>,
) -> Router {
    nest_under_service_prefix(attach_ready(create_router(state, identity, invoke), probe))
}

/// Serve the prefixed router (standalone binary).
///
/// # Errors
///
/// Returns an error when the HTTP server cannot bind or serve.
pub async fn create_app_routes(
    state: AppState,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    identity: Arc<IdentityService>,
    invoke: Arc<InvokeService>,
) -> anyhow::Result<()> {
    security_invariants::serve_hardened_router(
        create_prefixed_router(state, probe, identity, invoke),
        config,
    )
    .await
}

#[cfg(test)]
mod tests {
    use apparatus_contracts::INVOKE_PATH;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    use super::{nest_under_service_prefix, SERVICE_PREFIX};

    #[test]
    fn service_prefix_nests_health_and_ready() {
        assert_eq!(SERVICE_PREFIX, "/lazaret");
        assert_eq!(format!("{SERVICE_PREFIX}/health"), "/lazaret/health");
        assert_eq!(format!("{SERVICE_PREFIX}/ready"), "/lazaret/ready");
    }

    #[test]
    fn service_prefix_joins_invoke_path() {
        assert_eq!(format!("{SERVICE_PREFIX}{INVOKE_PATH}"), "/lazaret/invoke");
    }

    async fn post_status(router: &Router, uri: &str) -> StatusCode {
        router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("oneshot")
            .status()
    }

    #[tokio::test]
    async fn nest_under_service_prefix_mounts_invoke_once() {
        let inner = Router::new().route(INVOKE_PATH, post(|| async { StatusCode::NO_CONTENT }));
        let router = nest_under_service_prefix(inner);

        assert_eq!(
            post_status(&router, "/lazaret/invoke").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(post_status(&router, "/invoke").await, StatusCode::NOT_FOUND);
        assert_eq!(
            post_status(&router, "/lazaret/lazaret/invoke").await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post_status(&router, "/lazaret/invoke/").await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn internal_enrollment_nonces_rejects_unauthenticated_and_gateway_san() {
        use lazaret_domain::{EnrollmentNonceRegistrar, IdentityError};
        use std::sync::Arc;
        use std::time::Duration;
        use uuid::Uuid;

        struct NoopNonces;
        #[async_trait::async_trait]
        impl EnrollmentNonceRegistrar for NoopNonces {
            async fn issue_nonce(
                &self,
                _nonce: &str,
                _binding: Uuid,
                _generation: i64,
                _pod_uid: Uuid,
                _ttl: Duration,
            ) -> Result<(), IdentityError> {
                Ok(())
            }
        }

        let nonces: Arc<dyn EnrollmentNonceRegistrar> = Arc::new(NoopNonces);
        for san in [super::DEFAULT_OPERATOR_PEER_SAN, "envoy-mesh", ""] {
            let router = super::with_operator_nonces(Router::new(), nonces.clone(), san);
            let req = Request::builder()
                .method("POST")
                .uri(super::INTERNAL_ENROLLMENT_NONCES_PATH)
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "nonce": "0123456789abcdef0123456789abcdef",
                        "binding": Uuid::new_v4(),
                        "generation": 1,
                        "pod_uid": Uuid::new_v4(),
                        "ttl_secs": 60
                    })
                    .to_string(),
                ))
                .expect("request");
            let resp = router.oneshot(req).await.expect("oneshot");
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }
    }
}
