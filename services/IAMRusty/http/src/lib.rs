//! HTTP layer: Axum web server and endpoints
//!
//! This crate provides the HTTP interface for the application,
//! implementing the `OpenAPI` specification.

use axum::{
    extract::{DefaultBodyLimit, Request},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::post,
    Extension, Router,
};
use iam_configuration::{IdpConfig, ServerConfig};
use iam_domain::entity::events::reset_delivery::{
    RESET_DELIVERY_CLAIM_PATH, RESET_DELIVERY_COMPLETE_PATH,
};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::http::{AppState, PeerSanGuard, RouteBuilder};
use std::sync::Arc;

use crate::handlers::profile_email_verification;
use crate::handlers::session_checkpoint::session_checkpoint;
use crate::handlers::totp;
use crate::rate_limit::rate_limit_auth;

pub mod browser_session;
pub mod context_drift;
mod directory_enrollment;
pub mod error;
pub mod handlers;
pub mod honey_tripwire;
pub mod idp_registry;
pub mod oauth_browser;
pub mod oauth_state;
pub mod platform_user;
pub mod public_routes;
pub mod rate_limit;
pub mod security_context;
pub mod validation;
mod verified_address;

#[cfg(test)]
mod browser_admission_route_tests;

pub use error::{ApiError, AuthError};
pub use handlers::reset_delivery::ResetDeliveryCapability;
pub use handlers::session_checkpoint::SessionCheckpoint;
pub use handlers::session_fallback::{SessionFallback, SessionFallbackLimits};
pub use handlers::{
    auth::{
        check_username, internal_provider_token, jwks, oauth_callback, oauth_signup_callback,
        oauth_test_callback, resend_verification_email, revoke_provider_token, verify_email_post,
    },
    organization_signer::{
        configure_organization_signer, create_organization_managed_identity,
        disable_organization_signer, rotate_organization_signer, test_organization_signer,
        SignerRouteContext,
    },
    password_reset::{
        request_password_reset, reset_password_authenticated, reset_password_unauthenticated,
        validate_reset_token,
    },
    user::{get_user, patch_profile},
};
pub use oauth_state::{configure_oauth_state_secret, OAuthState};
pub use platform_user::{PlatformIssuer, PlatformUser};
pub use rate_limit::{
    configure_internal_service_token, configure_internal_service_token_with_mode,
};
pub use security_context::{IamHttpSecurityContext, InternalPeerSans};

pub const SERVICE_PREFIX: &str = "/iam";

/// Create the application routes using the fluent builder API.
///
/// `idp` is attached as an axum [`Extension`] so OAuth handlers resolve
/// redirect URIs from this app instance, not a process-wide lock.
/// `signer` enables Hive→IAM org-signer internal RPC (ADR-0306).
pub fn create_router(
    state: AppState,
    idp: Arc<IdpConfig>,
    signer: Option<Arc<SignerRouteContext>>,
    security: &IamHttpSecurityContext,
) -> Router {
    let browser_context = security.browser();
    let replicated_account = browser_context
        .as_ref()
        .is_some_and(|browser| browser.replicated_account());
    let browser = browser_session::router(state.clone(), browser_context);
    let peers = security.internal_peer_sans();
    let builder =
        organization_signer_routes(auth_routes(RouteBuilder::new(state).health_check()), peers);
    let builder = if let Some(peer) = security.hive_peer() {
        builder.route(
            "/internal/organizations/{org_id}/work-connections/v1",
            post(handlers::work_administration::dispatch)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(4096))
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(PeerSanGuard::new(&[peer.san.as_str()]))
                .layer(Extension(peer)),
        )
    } else {
        builder
    };
    let builder = internal_routes(builder, security.session_fallback(), peers)
        // Authenticated routes
        .route("/api/me", axum::routing::get(get_user).patch(patch_profile))
        .authenticated()
        .route(
            totp::STATUS,
            axum::routing::get(totp::status)
                .head(|| async { axum::http::StatusCode::METHOD_NOT_ALLOWED }),
        )
        .authenticated()
        .post(totp::ENROLLMENT, totp::begin)
        .authenticated()
        .post(totp::CONFIRM, totp::confirm)
        .authenticated()
        .delete(totp::CANCEL, totp::cancel)
        .authenticated()
        .get("/api/me/email-addresses", profile_email_verification::list)
        .authenticated()
        .route(
            "/api/me/email-verification/request",
            post(profile_email_verification::issue).layer(DefaultBodyLimit::max(1024)),
        )
        .authenticated()
        .route(
            "/api/me/email-verification/confirm",
            post(profile_email_verification::confirm).layer(DefaultBodyLimit::max(1024)),
        )
        .authenticated()
        .post(
            "/api/auth/password/reset-authenticated",
            reset_password_authenticated,
        )
        .authenticated();
    let builder = provider_token_routes(account_lifecycle_routes(builder), peers);

    let builder = if replicated_account {
        replicated_browser_routes(builder)
    } else {
        builder
    };
    let drift = Arc::new(context_drift::ContextDriftDetector::default());
    let mut router = builder
        .into_router()
        .merge(browser)
        .merge(honey_tripwire::router(Some(Arc::new(
            honey_tripwire::DefaultQuarantineHook,
        ))))
        .layer(middleware::from_fn_with_state(
            drift,
            context_drift::observe_request_context,
        ))
        .layer(middleware::from_fn(rate_limit_auth))
        .layer(middleware::from_fn(browser_session::response_policy))
        .layer(Extension(idp));
    if let Some(signer) = signer {
        router = router.layer(Extension(signer));
    }
    attach_security_context(router, security)
}

fn account_lifecycle_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .get(
            "/api/me/lifecycle",
            handlers::account_lifecycle::get_summary,
        )
        .authenticated()
        .get(
            "/api/me/lifecycle/responsibilities",
            handlers::account_lifecycle::assess_responsibilities,
        )
        .authenticated()
        .route(
            "/api/me/lifecycle/suspend",
            post(handlers::account_lifecycle::suspend_account).layer(DefaultBodyLimit::max(512)),
        )
        .authenticated()
        .route(
            "/api/me/lifecycle/deletion",
            post(handlers::account_lifecycle::request_deletion).layer(DefaultBodyLimit::max(1024)),
        )
        .authenticated()
}

fn replicated_browser_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .get("/api/browser/account", browser_session::replicated_account)
        .authenticated()
}

fn attach_security_context(router: Router, security: &IamHttpSecurityContext) -> Router {
    router
        .layer(Extension(security.browser()))
        .layer(Extension(security.platform_issuer()))
        .layer(Extension(security.rate_limiter()))
        .layer(Extension(security.oauth()))
        .layer(Extension(security.profile_email_verification()))
        .layer(Extension(security.totp()))
        .layer(Extension(security.session_checkpoint()))
        .layer(Extension(security.reset_delivery()))
        .layer(Extension(security.account_lifecycle()))
}

fn auth_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .get("/.well-known/jwks.json", jwks)
        .post("/api/auth/verify", verify_email_post)
        .post("/api/auth/resend-verification", resend_verification_email)
        .get("/api/auth/username/check", check_username)
        .post("/api/auth/password/reset-request", request_password_reset)
        .post("/api/auth/password/reset-validate", validate_reset_token)
        .post(
            "/api/auth/password/reset-confirm",
            reset_password_unauthenticated,
        )
        .get("/api/auth/{provider_name}/callback", oauth_callback)
        .get(
            "/api/auth/{provider_name}/test-callback",
            oauth_test_callback,
        )
        .get(
            "/api/auth/{provider_name}/signup-callback",
            oauth_signup_callback,
        )
}

fn apply_provider_peer_guard(
    builder: RouteBuilder,
    peers: Option<&InternalPeerSans>,
) -> RouteBuilder {
    if let Some(peers) = peers {
        let refs: Vec<&str> = peers.provider_token.iter().map(String::as_str).collect();
        builder.require_peer_san(&refs)
    } else {
        builder
    }
}

pub(crate) const STATIC_S2S_HEADERS: &[&str] = &[
    "x-iam-internal-token",
    "x-iam-session-fallback-token",
    "x-iam-checkpoint-token",
    "x-iam-reset-delivery-token",
    "x-iam-directory-enrollment-token",
    "x-iam-directory-link-token",
];

/// Marker inserted strictly after `PeerSanGuard` succeeds and all static S2S
/// shared-secret headers have been confirmed absent.
/// The private unit field prevents external crates from forging this marker.
#[derive(Clone, Copy, Debug)]
pub struct MtlsAdmitted(());

impl MtlsAdmitted {
    #[cfg(test)]
    pub(crate) const fn for_test() -> Self {
        Self(())
    }
}

pub(crate) fn has_static_s2s_header(headers: &HeaderMap) -> bool {
    STATIC_S2S_HEADERS
        .iter()
        .any(|name| headers.contains_key(*name))
}

async fn mtls_only_guard(mut request: Request, next: Next) -> Result<Response, StatusCode> {
    if has_static_s2s_header(request.headers()) {
        return Err(StatusCode::FORBIDDEN);
    }
    request.extensions_mut().insert(MtlsAdmitted(()));
    Ok(next.run(request).await)
}

fn provider_token_routes(builder: RouteBuilder, peers: Option<&InternalPeerSans>) -> RouteBuilder {
    let token = post(internal_provider_token);
    let revoke = axum::routing::delete(revoke_provider_token);
    let (token, revoke) = if peers.is_some() {
        (
            token.route_layer(middleware::from_fn(mtls_only_guard)),
            revoke.route_layer(middleware::from_fn(mtls_only_guard)),
        )
    } else {
        (token, revoke)
    };
    let builder = apply_provider_peer_guard(
        builder
            .route("/internal/{provider_name}/token", token)
            .authenticated(),
        peers,
    );
    apply_provider_peer_guard(
        builder
            .route("/internal/{provider_name}/revoke", revoke)
            .authenticated(),
        peers,
    )
}

fn peer_guard(names: &[String]) -> PeerSanGuard {
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    PeerSanGuard::new(&refs)
}

fn organization_signer_routes(
    builder: RouteBuilder,
    peers: Option<&InternalPeerSans>,
) -> RouteBuilder {
    let routes = [
        (
            "/internal/organizations/{org_id}/signer/configure",
            post(configure_organization_signer),
        ),
        (
            "/internal/organizations/{org_id}/signer/test",
            post(test_organization_signer),
        ),
        (
            "/internal/organizations/{org_id}/signer/rotate",
            post(rotate_organization_signer),
        ),
        (
            "/internal/organizations/{org_id}/signer/disable",
            post(disable_organization_signer),
        ),
        (
            "/internal/organizations/{org_id}/identities",
            post(create_organization_managed_identity),
        ),
    ];
    routes.into_iter().fold(builder, |builder, (path, method)| {
        let bounded = method.layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(4096));
        let guarded = if let Some(peers) = peers {
            bounded
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(peer_guard(&peers.hive))
        } else {
            bounded
        };
        builder.route(path, guarded)
    })
}

fn internal_routes(
    builder: RouteBuilder,
    fallback: Option<Arc<SessionFallback>>,
    peers: Option<&InternalPeerSans>,
) -> RouteBuilder {
    let claim = post(handlers::reset_delivery::claim).layer(DefaultBodyLimit::max(512));
    let complete = post(handlers::reset_delivery::complete).layer(DefaultBodyLimit::max(512));
    let checkpoint = post(session_checkpoint).layer(DefaultBodyLimit::max(256));
    let run_due = post(handlers::account_lifecycle::internal_run_due_erasures)
        .layer(DefaultBodyLimit::max(256));
    let (claim, complete, checkpoint, run_due) = if let Some(peers) = peers {
        (
            claim
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(peer_guard(&peers.telegraph)),
            complete
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(peer_guard(&peers.telegraph)),
            checkpoint
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(peer_guard(&peers.ext_authz)),
            run_due
                .route_layer(middleware::from_fn(mtls_only_guard))
                .route_layer(peer_guard(&peers.erasure)),
        )
    } else {
        (claim, complete, checkpoint, run_due)
    };
    let builder = builder
        .route(RESET_DELIVERY_CLAIM_PATH, claim)
        .route(RESET_DELIVERY_COMPLETE_PATH, complete)
        .route("/internal/auth/session-liveness/checkpoint", checkpoint)
        .route("/internal/account-lifecycle/v1/erasure/run-due", run_due);
    match fallback {
        Some(lane) => {
            let route = post(handlers::session_fallback::browser_fallback)
                .route_layer(DefaultBodyLimit::max(256))
                .route_layer(Extension(lane));
            let route = if let Some(peers) = peers {
                route
                    .route_layer(middleware::from_fn(mtls_only_guard))
                    .route_layer(peer_guard(&peers.ext_authz))
            } else {
                route
            };
            builder.route("/internal/auth/browser-session/fallback", route)
        }
        None => builder,
    }
}

/// Create the IAM router under its bounded-context prefix.
pub fn create_prefixed_router(
    state: AppState,
    probe: Arc<ReadinessProbe>,
    idp: Arc<IdpConfig>,
    signer: Option<Arc<SignerRouteContext>>,
    security: &IamHttpSecurityContext,
) -> Router {
    let router = create_router(state, idp, signer, security);
    let router = if let Some(enrollment) = &security.directory_enrollment {
        router.merge(enrollment.standalone_router())
    } else {
        router
    };
    let router = if let Some(check) = &security.verified_address {
        router.merge(check.standalone_router())
    } else {
        router
    };
    Router::new().nest(SERVICE_PREFIX, attach_ready(router, probe))
}

/// Create and start the application routes using the fluent builder API.
///
/// # Errors
///
/// Returns an error when the HTTP server cannot bind or serve the router.
pub async fn create_app_routes(
    state: AppState,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    idp: Arc<IdpConfig>,
    signer: Option<Arc<SignerRouteContext>>,
    security: Arc<IamHttpSecurityContext>,
) -> anyhow::Result<()> {
    let app = create_prefixed_router(state, probe, idp, signer, &security);
    let app = if config.tls_enabled && (config.port == 0 || config.port == config.tls_port) {
        browser_session::for_tls_listener(app)
    } else {
        app
    };
    security_invariants::serve_hardened_router(app, config).await
}

#[cfg(test)]
mod internal_route_guard_tests {
    use super::{
        internal_routes, organization_signer_routes, provider_token_routes, InternalPeerSans,
    };
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use rustycog::{
        config::AuthConfig,
        http::{AppState, RouteBuilder, UserIdExtractor},
        permission::InMemoryPermissionChecker,
    };
    use std::sync::Arc;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let mut auth = AuthConfig::default();
        auth.jwt.hs256_secret = Some("fixture-only-key".into());
        auth.jwt.platform_issuer = Some("https://platform.example/iam".into());
        auth.jwt.allow_historical_platform_issuer = Some(false);
        let extractor = UserIdExtractor::new(auth).expect("extractor");
        AppState::new(
            Arc::new(rustycog::command::GenericCommandService::new(Arc::new(
                rustycog::command::CommandRegistry::new(),
            ))),
            extractor,
            Arc::new(InMemoryPermissionChecker::new()),
        )
    }

    #[tokio::test]
    async fn internal_and_signer_routes_enforce_mtls_peer_guards_when_configured() {
        let peers = InternalPeerSans {
            hive: vec!["hive-service".into()],
            ext_authz: vec!["ext-authz".into()],
            telegraph: vec!["telegraph-service".into()],
            provider_token: Vec::new(),
            erasure: Vec::new(),
        };
        let guarded = provider_token_routes(
            internal_routes(
                organization_signer_routes(RouteBuilder::new(test_state()), Some(&peers)),
                None,
                Some(&peers),
            ),
            Some(&peers),
        )
        .into_router();
        for (method, path) in [
            (
                Method::POST,
                "/internal/organizations/00000000-0000-0000-0000-000000000001/signer/rotate",
            ),
            (Method::POST, "/internal/auth/session-liveness/checkpoint"),
            (Method::POST, "/internal/github/token"),
            (Method::DELETE, "/internal/github/revoke"),
        ] {
            let resp = guarded
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .body(Body::empty())
                        .expect("req"),
                )
                .await
                .expect("resp");
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{path}");
        }
        let unguarded = internal_routes(
            organization_signer_routes(RouteBuilder::new(test_state()), None),
            None,
            None,
        )
        .into_router();
        let resp = unguarded
            .oneshot(
                Request::post("/internal/auth/session-liveness/checkpoint")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_ne!(resp.status(), StatusCode::NOT_FOUND);
        assert!(super::has_static_s2s_header(&{
            let mut h = axum::http::HeaderMap::new();
            h.insert("x-iam-internal-token", "legacy".parse().expect("hdr"));
            h
        }));
    }

    #[tokio::test]
    async fn mtls_only_guard_rejects_static_s2s_headers_and_marks_admitted() {
        use axum::{middleware, routing::get, Extension, Router};
        let app = Router::new().route(
            "/internal",
            get(
                |admitted: Option<Extension<super::MtlsAdmitted>>| async move {
                    if admitted.is_some() {
                        StatusCode::OK
                    } else {
                        StatusCode::FORBIDDEN
                    }
                },
            )
            .route_layer(middleware::from_fn(super::mtls_only_guard)),
        );
        let ok = app
            .clone()
            .oneshot(Request::get("/internal").body(Body::empty()).expect("req"))
            .await
            .expect("resp");
        assert_eq!(ok.status(), StatusCode::OK);
        for header_name in super::STATIC_S2S_HEADERS {
            let resp = app
                .clone()
                .oneshot(
                    Request::get("/internal")
                        .header(*header_name, "legacy")
                        .body(Body::empty())
                        .expect("req"),
                )
                .await
                .expect("resp");
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{header_name}");
        }
    }
}
