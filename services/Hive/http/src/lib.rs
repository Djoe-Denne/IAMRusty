use axum::{
    extract::DefaultBodyLimit,
    routing::{delete, get, patch, post, put},
    Extension, Router,
};
use hive_application::organization_admission::SharedBudget;
use hive_configuration::ServerConfig;
use organization_admission::scoped;
use readiness::{attach_ready, ReadinessProbe};
use rustycog::http::{AppState, RouteBuilder};
use rustycog::permission::Permission;
use std::sync::Arc;

pub mod error;
pub mod handlers;
mod organization_admission;
mod project_admission;
pub mod validation;

pub use error::HttpError;
pub use handlers::*;
pub use validation::{validate_pagination, validate_query_params, ValidatedJson};

pub const SERVICE_PREFIX: &str = "/hive";

/// Create the application routes using the fluent builder API
///
/// `RustyCog` installs authentication and permission guards outside `scoped`.
/// The application supplies the shared budget through a router extension.
/// The invitation acceptance route requires an authenticated principal and
/// charges inside its command after recipient verification.
pub fn create_router(state: AppState) -> Router {
    let builder = RouteBuilder::new(state)
        .health_check()
        .get("/api/organizations/search", search_organizations)
        .might_be_authenticated()
        .post("/api/organizations", create_organization)
        .authenticated()
        .get("/api/organizations", list_organizations)
        .authenticated()
        .route(
            "/api/organizations/{organization_id}",
            scoped(get(get_organization)),
        )
        .authenticated()
        .with_permission_on(Permission::Read, "organization")
        .route(
            "/api/organizations/{organization_id}",
            scoped(put(update_organization)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}",
            scoped(delete(delete_organization)),
        )
        .authenticated()
        .with_permission_on(Permission::Owner, "organization")
        .route(
            "/api/organizations/{organization_id}/sync-jobs",
            scoped(post(start_sync_job)),
        )
        .authenticated()
        .with_permission_on(Permission::Write, "organization")
        .route(
            "/api/organizations/{organization_id}/external-links",
            scoped(post(create_external_link)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization");
    with_account_lifecycle_routes(with_organization_signer_routes(with_invitation_routes(
        with_membership_routes(builder),
    )))
    .into_router()
    .merge(readiness::honey::router())
}

fn with_account_lifecycle_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .get(
            "/api/me/responsibilities",
            handlers::account_lifecycle::get_my_organization_responsibilities,
        )
        .authenticated()
        .get(
            "/api/me/succession-transfers",
            handlers::account_lifecycle::list_my_incoming_org_transfers,
        )
        .authenticated()
        .route(
            "/api/organizations/{organization_id}/archive",
            scoped(post(handlers::account_lifecycle::archive_organization)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/unarchive",
            scoped(post(handlers::account_lifecycle::unarchive_organization)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/succession-transfers",
            scoped(post(
                handlers::account_lifecycle::create_org_succession_transfer,
            )),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/succession-transfers/{transfer_id}/cancel",
            scoped(post(
                handlers::account_lifecycle::cancel_org_succession_transfer,
            )),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "organization", "organization_id")
        .post(
            "/api/succession-transfers/{transfer_id}/accept",
            handlers::account_lifecycle::accept_org_succession_transfer,
        )
        .authenticated()
        .post(
            "/api/succession-transfers/{transfer_id}/decline",
            handlers::account_lifecycle::decline_org_succession_transfer,
        )
        .authenticated()
}

fn with_membership_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .route(
            "/api/organizations/{organization_id}/roles",
            scoped(get(list_roles)),
        )
        .authenticated()
        .with_permission_on(Permission::Read, "organization")
        .route(
            "/api/organizations/{organization_id}/roles/{role_id}",
            scoped(get(get_role)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Read, "organization", "organization_id")
        .route(
            "/api/organizations/{organization_id}/members",
            scoped(post(add_member)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/members/{user_id}",
            scoped(delete(remove_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "organization", "organization_id")
        .route(
            "/api/organizations/{organization_id}/members",
            scoped(get(list_members)),
        )
        .authenticated()
        .with_permission_on(Permission::Read, "organization")
        .route(
            "/api/organizations/{organization_id}/members/{user_id}",
            scoped(get(get_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Read, "organization", "organization_id")
        .route(
            "/api/organizations/{organization_id}/members/{user_id}",
            scoped(patch(update_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "organization", "organization_id")
}

fn with_invitation_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .route(
            "/api/organizations/{organization_id}/invitations",
            scoped(post(create_invitation)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/invitations/{invitation_id}",
            scoped(delete(cancel_invitation)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "organization", "organization_id")
        .route(
            "/api/invitations/accept",
            post(accept_invitation_json)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(1024)),
        )
        .authenticated()
}

fn with_organization_signer_routes(builder: RouteBuilder) -> RouteBuilder {
    let builder = handlers::custody::routes(builder);
    handlers::work_connections::routes(handlers::directory::routes(builder))
        // Organization signer (Hive → IAM ADR-0306)
        .route(
            "/api/organizations/{organization_id}/signer/configure",
            scoped(post(configure_organization_signer)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/signer/test",
            scoped(post(test_organization_signer)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/signer/rotate",
            scoped(post(rotate_organization_signer)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .route(
            "/api/organizations/{organization_id}/signer/disable",
            scoped(post(disable_organization_signer)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
}

/// Create the Hive router under its bounded-context prefix.
pub fn create_prefixed_router(state: AppState, probe: Arc<ReadinessProbe>) -> Router {
    Router::new().nest(SERVICE_PREFIX, attach_ready(create_router(state), probe))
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
    budget: SharedBudget,
) -> anyhow::Result<()> {
    let routes = create_prefixed_router(state, probe).layer(Extension(budget));
    security_invariants::serve_hardened_router(routes, config).await
}

/// # Errors
/// Refuses an unpinned project workload or a listener without client verification.
pub async fn serve_with_directory(
    state: AppState,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    peer: hive_configuration::directory_enrollment::ProjectPeer,
    budget: SharedBudget,
) -> anyhow::Result<()> {
    serve_with_private(state, config, probe, Some(peer), None, budget).await
}

/// Serve Hive's prefixed routes plus optional private mTLS-authenticated routes.
///
/// # Errors
/// Refuses any private route without TLS client certificate verification or an unpinned peer.
pub async fn serve_with_private(
    state: AppState,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    peer: Option<hive_configuration::directory_enrollment::ProjectPeer>,
    private_routes: Option<Router>,
    budget: SharedBudget,
) -> anyhow::Result<()> {
    let mut routes = create_prefixed_router(state.clone(), probe).layer(Extension(budget));
    if let Some(peer) = peer {
        anyhow::ensure!(
            config.tls_enabled
                && config.port == 0
                && !config.tls_client_ca_path.trim().is_empty()
                && peer.client_leaf_sha256 != [0; 32]
                && peer.token_sha256 != [0; 32]
                && peer
                    .custody_token_sha256
                    .is_none_or(|pin| pin != [0; 32] && pin != peer.token_sha256),
            "Invalid directory decision peer"
        );
        routes = routes.merge(project_admission::routes(state, peer));
    }
    if let Some(extra) = private_routes {
        anyhow::ensure!(
            config.tls_enabled
                && config.tls_require_client_cert
                && !config.tls_client_ca_path.trim().is_empty(),
            "Private authorization routes require verified TLS client certificates"
        );
        routes = routes.merge(extra);
    }
    security_invariants::serve_hardened_router(routes, config).await
}
