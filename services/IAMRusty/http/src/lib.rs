//! HTTP layer: Axum web server and endpoints
//!
//! This crate provides the HTTP interface for the application,
//! implementing the `OpenAPI` specification.

use axum::{extract::DefaultBodyLimit, middleware, routing::post, Extension, Router};
use iam_configuration::{IdpConfig, ServerConfig};
use iam_domain::entity::events::reset_delivery::{
    RESET_DELIVERY_CLAIM_PATH, RESET_DELIVERY_COMPLETE_PATH,
};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::http::{AppState, RouteBuilder};
use std::sync::Arc;

use crate::handlers::mesh_echo::mesh_echo_headers;
use crate::handlers::profile_email_verification;
use crate::handlers::session_checkpoint::session_checkpoint;
use crate::handlers::session_fallback::session_fallback;
use crate::handlers::session_liveness::session_liveness;
use crate::handlers::totp;
use crate::rate_limit::rate_limit_auth;

pub mod browser_session;
pub mod error;
pub mod handlers;
pub mod idp_registry;
pub mod oauth_browser;
pub mod oauth_state;
pub mod platform_user;
pub mod public_routes;
pub mod rate_limit;
pub mod security_context;
pub mod validation;

#[cfg(test)]
mod session_liveness_route_tests;

pub use error::{ApiError, AuthError};
pub use handlers::reset_delivery::ResetDeliveryCapability;
pub use handlers::session_checkpoint::SessionCheckpoint;
pub use handlers::session_fallback::{SessionFallback, SessionFallbackLimits};
pub use handlers::{
    auth::{
        check_username, complete_registration, confirm_provider_signup,
        generate_relink_provider_start_url, internal_provider_token, jwks, login, oauth_callback,
        oauth_link_start, oauth_login_start, oauth_signup_callback, oauth_signup_start,
        relink_provider_callback, resend_verification_email, revoke_provider_token, signup,
        verify_email,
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
    token::refresh_token,
    user::{get_user, patch_profile},
};
pub use oauth_state::{configure_oauth_state_secret, OAuthState};
pub use platform_user::{PlatformIssuer, PlatformUser};
pub use rate_limit::configure_internal_service_token;
pub use security_context::IamHttpSecurityContext;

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
    let builder = auth_routes(RouteBuilder::new(state).health_check(), replicated_account)
        // Internal org-signer RPC — NOT `.authenticated()`; token gate only.
        .post(
            "/internal/organizations/{org_id}/signer/configure",
            configure_organization_signer,
        )
        .post(
            "/internal/organizations/{org_id}/signer/test",
            test_organization_signer,
        )
        .post(
            "/internal/organizations/{org_id}/signer/rotate",
            rotate_organization_signer,
        )
        .post(
            "/internal/organizations/{org_id}/signer/disable",
            disable_organization_signer,
        )
        .post(
            "/internal/organizations/{org_id}/identities",
            create_organization_managed_identity,
        );
    let fallback = security.session_fallback();
    let builder = session_liveness_routes(builder, fallback.clone())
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
        .authenticated()
        // In mesh mode AuthUser comes from the envoy-mesh peer's principal,
        // not a user JWT. Both S2S handlers also require the internal token gate.
        .post("/internal/{provider_name}/token", internal_provider_token)
        .authenticated()
        .delete("/internal/{provider_name}/revoke", revoke_provider_token)
        .authenticated();

    let builder = if replicated_account {
        replicated_browser_routes(builder, fallback)
    } else {
        builder
    };
    let mut router = builder
        .into_router()
        .merge(browser)
        .route(
            "/mesh/echo-headers",
            axum::routing::get(mesh_echo_headers).post(mesh_echo_headers),
        )
        .layer(middleware::from_fn(rate_limit_auth))
        .layer(middleware::from_fn(browser_session::response_policy))
        .layer(Extension(idp));
    if let Some(signer) = signer {
        router = router.layer(Extension(signer));
    }
    attach_security_context(router, security)
}

fn replicated_browser_routes(
    builder: RouteBuilder,
    fallback: Option<Arc<SessionFallback>>,
) -> RouteBuilder {
    let builder = builder
        .get("/api/browser/account", browser_session::replicated_account)
        .authenticated();
    match fallback {
        Some(lane) => builder.route(
            "/internal/auth/browser-session/fallback",
            post(handlers::session_fallback::browser_fallback)
                .route_layer(DefaultBodyLimit::max(256))
                .route_layer(Extension(lane)),
        ),
        None => builder,
    }
}

fn attach_security_context(router: Router, security: &IamHttpSecurityContext) -> Router {
    router
        .layer(Extension(security.browser()))
        .layer(Extension(security.platform_issuer()))
        .layer(Extension(security.rate_limiter()))
        .layer(Extension(security.oauth()))
        .layer(Extension(security.profile_email_verification()))
        .layer(Extension(security.totp()))
        .layer(Extension(security.session_liveness()))
        .layer(Extension(security.session_checkpoint()))
        .layer(Extension(security.reset_delivery()))
}

fn auth_routes(builder: RouteBuilder, browser_only: bool) -> RouteBuilder {
    let builder = builder
        .get("/.well-known/jwks.json", jwks)
        .get("/api/auth/verify", verify_email)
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
            "/api/auth/{provider_name}/signup-callback",
            oauth_signup_callback,
        );
    if browser_only {
        return builder;
    }

    builder
        .post("/api/auth/signup", signup)
        .post("/api/auth/login", login)
        .post("/api/auth/complete-registration", complete_registration)
        .get("/api/auth/{provider_name}/login", oauth_login_start)
        .get("/api/auth/{provider_name}/signup", oauth_signup_start)
        .get("/api/auth/{provider_name}/link", oauth_link_start)
        .authenticated()
        .get(
            "/api/auth/{provider_name}/relink-start",
            generate_relink_provider_start_url,
        )
        .authenticated()
        .get(
            "/api/auth/{provider_name}/relink-callback",
            relink_provider_callback,
        )
        .route(
            "/api/auth/provider-signup/confirm",
            post(confirm_provider_signup).layer(DefaultBodyLimit::max(1024)),
        )
        .post("/api/token/refresh", refresh_token)
}

fn session_liveness_routes(
    builder: RouteBuilder,
    fallback: Option<Arc<SessionFallback>>,
) -> RouteBuilder {
    let builder = builder
        .route(
            RESET_DELIVERY_CLAIM_PATH,
            post(handlers::reset_delivery::claim).layer(DefaultBodyLimit::max(512)),
        )
        .route(
            RESET_DELIVERY_COMPLETE_PATH,
            post(handlers::reset_delivery::complete).layer(DefaultBodyLimit::max(512)),
        )
        .route(
            "/internal/auth/session-liveness",
            post(session_liveness).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/internal/auth/session-liveness/checkpoint",
            post(session_checkpoint).layer(DefaultBodyLimit::max(256)),
        );
    match fallback {
        Some(lane) => builder.route(
            "/internal/auth/session-liveness/fallback",
            post(session_fallback)
                .route_layer(DefaultBodyLimit::max(1024))
                .route_layer(Extension(lane)),
        ),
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
    Router::new().nest(
        SERVICE_PREFIX,
        attach_ready(create_router(state, idp, signer, security), probe),
    )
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
    rustycog::http::serve_router(app, config).await
}
