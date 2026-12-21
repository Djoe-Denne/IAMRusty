use axum::{extract::DefaultBodyLimit, routing::post, Router};
use hive_configuration::ServerConfig;
use readiness::{attach_ready, ReadinessProbe};
use rustycog::http::{AppState, RouteBuilder};
use rustycog::permission::Permission;
use std::sync::Arc;

pub mod error;
pub mod handlers;
mod project_admission;
pub mod validation;

pub use error::HttpError;
pub use handlers::*;
pub use validation::{validate_pagination, validate_query_params, ValidatedJson};

pub const SERVICE_PREFIX: &str = "/hive";

/// Create the application routes using the fluent builder API
///
/// All authorization goes through `AppState.permission_checker` (set up in
/// `hive_setup`) which talks to the centralized `OpenFGA` store. Org-scoped
/// routes check `"organization"`. Nested member/role/invitation routes bind
/// `{organization_id}` via `with_permission_on_param` so the last UUID
/// (`user_id`, `role_id`, `invitation_id`) is not used as the object id.
/// Both invitation acceptance routes require an authenticated principal.
/// Membership is decided by the invitation writer after recipient verification.
pub fn create_router(state: AppState) -> Router {
    let builder = with_invitation_routes(
        RouteBuilder::new(state)
            .health_check()
            // Search remains public (Public orgs only). GET by id requires membership.
            .get("/api/organizations/search", search_organizations)
            .might_be_authenticated()
            .get("/api/organizations/{organization_id}", get_organization)
            .authenticated()
            .with_permission_on(Permission::Read, "organization")
            // Authenticated organization routes
            .post("/api/organizations", create_organization)
            .authenticated()
            .put("/api/organizations/{organization_id}", update_organization)
            .authenticated()
            .with_permission_on(Permission::Admin, "organization")
            .delete("/api/organizations/{organization_id}", delete_organization)
            .authenticated()
            .with_permission_on(Permission::Admin, "organization")
            .get("/api/organizations", list_organizations)
            .authenticated()
            // Sync job routes
            .post(
                "/api/organizations/{organization_id}/sync-jobs",
                start_sync_job,
            )
            .authenticated()
            .with_permission_on(Permission::Write, "organization")
            // Role routes
            .get("/api/organizations/{organization_id}/roles", list_roles)
            .authenticated()
            .with_permission_on(Permission::Read, "organization")
            .get(
                "/api/organizations/{organization_id}/roles/{role_id}",
                get_role,
            )
            .authenticated()
            .with_permission_on_param(Permission::Read, "organization", "organization_id")
            // Member routes (scoped to the organization in OpenFGA)
            .post("/api/organizations/{organization_id}/members", add_member)
            .authenticated()
            .with_permission_on(Permission::Write, "organization")
            .delete(
                "/api/organizations/{organization_id}/members/{user_id}",
                remove_member,
            )
            .authenticated()
            .with_permission_on_param(Permission::Write, "organization", "organization_id")
            .get("/api/organizations/{organization_id}/members", list_members)
            .authenticated()
            .with_permission_on(Permission::Read, "organization")
            .get(
                "/api/organizations/{organization_id}/members/{user_id}",
                get_member,
            )
            .authenticated()
            .with_permission_on_param(Permission::Read, "organization", "organization_id")
            .patch(
                "/api/organizations/{organization_id}/members/{user_id}",
                update_member,
            )
            .authenticated()
            .with_permission_on_param(Permission::Write, "organization", "organization_id"),
    );
    with_organization_signer_routes(
        builder
            // External link routes (admin-only action on the parent organization)
            .post(
                "/api/organizations/{organization_id}/external-links",
                create_external_link,
            )
            .authenticated()
            .with_permission_on(Permission::Admin, "organization"),
    )
    .into_router()
}

fn with_invitation_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        .post(
            "/api/organizations/{organization_id}/invitations",
            create_invitation,
        )
        .authenticated()
        .with_permission_on(Permission::Write, "organization")
        .delete(
            "/api/organizations/{organization_id}/invitations/{invitation_id}",
            cancel_invitation,
        )
        .authenticated()
        .with_permission_on_param(Permission::Write, "organization", "organization_id")
        .route(
            "/api/invitations/accept",
            post(accept_invitation_json)
                .layer::<_, std::convert::Infallible>(DefaultBodyLimit::max(1024)),
        )
        .authenticated()
        .post("/api/invitations/{token}/accept", accept_invitation)
        .authenticated()
}

fn with_organization_signer_routes(builder: RouteBuilder) -> RouteBuilder {
    let builder = handlers::custody::routes(builder);
    handlers::work_connections::routes(handlers::directory::routes(builder))
        // Organization signer (Hive → IAM ADR-0306)
        .post(
            "/api/organizations/{organization_id}/signer/configure",
            configure_organization_signer,
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .post(
            "/api/organizations/{organization_id}/signer/test",
            test_organization_signer,
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .post(
            "/api/organizations/{organization_id}/signer/rotate",
            rotate_organization_signer,
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "organization")
        .post(
            "/api/organizations/{organization_id}/signer/disable",
            disable_organization_signer,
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
) -> anyhow::Result<()> {
    rustycog::http::serve_router(create_prefixed_router(state, probe), config).await
}

/// # Errors
/// Refuses an unpinned project workload or a listener without client verification.
pub async fn serve_with_directory(
    state: AppState,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    peer: hive_configuration::directory_enrollment::ProjectPeer,
) -> anyhow::Result<()> {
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
    let routes =
        create_prefixed_router(state.clone(), probe).merge(project_admission::routes(state, peer));
    rustycog::http::serve_router(routes, config).await
}
