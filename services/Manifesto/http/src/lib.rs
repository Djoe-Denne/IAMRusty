use axum::{
    extract::DefaultBodyLimit,
    middleware,
    routing::{get, post, put},
    Router,
};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::config::ServerConfig;
use rustycog::http::{auth_middleware, AppState, RouteBuilder, UserIdExtractor};
use rustycog::permission::Permission;
use std::sync::Arc;

pub mod error;
pub mod handlers;
pub mod runtime_service_origin;
pub use runtime_service_origin::{
    RejectRuntimeServiceOrigin, RuntimeServiceOriginAuth, RuntimeServiceOriginAuthenticator,
};

pub use error::HttpError;
pub use handlers::*;

pub const SERVICE_PREFIX: &str = "/manifesto";

/// Create the application routes using the fluent builder API.
///
/// Every guarded route delegates to the centralized `PermissionChecker`
/// wired into `AppState` (`OpenFGA` in production). Project-scoped routes use
/// the `"project"` object type; component-scoped routes use `"component"`.
/// Members, permission grants, and archives all collapse to project-level
/// relations.
///
/// The binding grant snapshot GET is verified with a dedicated platform
/// extractor (`grant_snapshot_auth`), not IAM `[auth.jwt]`.
pub fn create_router(
    state: AppState,
    grant_snapshot_auth: Arc<UserIdExtractor>,
    runtime_origin_auth: RuntimeServiceOriginAuth,
) -> Router {
    let builder = attach_project_routes(RouteBuilder::new(state.clone()).health_check());
    let builder = attach_component_routes(builder);
    let builder = attach_member_routes(builder);
    attach_permission_routes(builder)
        .into_router()
        .layer(axum::middleware::map_response(private_response))
        .merge(binding_snapshot_routes(state.clone(), grant_snapshot_auth))
        .merge(runtime_control_routes(state, runtime_origin_auth))
}

async fn private_response(mut response: axum::response::Response) -> axum::response::Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn runtime_control_routes(
    state: AppState,
    runtime_origin_auth: RuntimeServiceOriginAuth,
) -> Router {
    use handlers::runtime_control::{
        get_runtime_binding, list_runtime_bindings, runtime_begin_effect, runtime_complete_effect,
        runtime_register_instance, runtime_report_observation, runtime_revoke_instance,
        runtime_writer_lease,
    };
    Router::new()
        .route(
            "/internal/apparatus/runtime/bindings",
            get(list_runtime_bindings),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}",
            get(get_runtime_binding),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/writer-lease",
            post(runtime_writer_lease),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/observation",
            put(runtime_report_observation),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/instances/{instance_id}",
            put(runtime_register_instance),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/instances/{instance_id}/revoke",
            post(runtime_revoke_instance),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/effects/begin",
            post(runtime_begin_effect),
        )
        .route(
            "/internal/apparatus/runtime/bindings/{binding_id}/effects/{effect_id}/complete",
            post(runtime_complete_effect),
        )
        .route_layer(middleware::from_fn_with_state(
            runtime_origin_auth,
            runtime_service_origin::authenticate_runtime_origin,
        ))
        .layer(DefaultBodyLimit::max(
            apparatus_contracts::runtime::MAX_RUNTIME_BODY_BYTES,
        ))
        .with_state(state)
}

fn binding_snapshot_routes(state: AppState, grant_snapshot_auth: Arc<UserIdExtractor>) -> Router {
    Router::new()
        .route(
            "/api/projects/{project_id}/bindings/{component_id}",
            get(get_binding_grant_snapshot),
        )
        .route_layer(middleware::from_fn_with_state(
            grant_snapshot_auth,
            auth_middleware,
        ))
        .with_state(state)
}

fn attach_project_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Project routes
        .get("/api/projects", list_projects)
        .might_be_authenticated()
        .get("/api/projects/{project_id}", get_project)
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        .get("/api/projects/{project_id}/details", get_project_detail)
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        // Consent write stays IAM + project Admin. Snapshot GET is merged below.
        .put(
            "/api/projects/{project_id}/bindings/{component_id}/consents",
            upsert_binding_consent,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        // Authenticated project routes
        .post("/api/projects", create_project)
        .authenticated()
        .post(
            "/api/projects/{project_id}/private-content",
            private_project_content,
        )
        .authenticated()
        .with_permission_on_param(Permission::Write, "project", "project_id")
        .put("/api/projects/{project_id}", update_project)
        .authenticated()
        .with_permission_on(Permission::Write, "project")
        .delete("/api/projects/{project_id}", delete_project)
        .authenticated()
        .with_permission_on(Permission::Owner, "project")
        .post("/api/projects/{project_id}/publish", publish_project)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .post("/api/projects/{project_id}/archive", archive_project)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .post("/api/projects/{project_id}/suspend", suspend_project)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .post("/api/projects/{project_id}/resume", resume_project)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .post(
            "/api/projects/{project_id}/transfer-ownership",
            transfer_ownership,
        )
        .authenticated()
        .with_permission_on(Permission::Owner, "project")
}

fn attach_component_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Component GET/PATCH/DELETE take a component UUID after `{project_id}`.
        // Bind the check to `project_id` so AuthZ is project-scoped, not
        // `project:{component_id}`.
        .get("/api/projects/{project_id}/components", list_components)
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        .get(
            "/api/projects/{project_id}/components/{component_id}",
            get_component,
        )
        .might_be_authenticated()
        .with_permission_on_param(Permission::Read, "project", "project_id")
        .post("/api/projects/{project_id}/components", add_component)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .patch(
            "/api/projects/{project_id}/components/{component_id}",
            update_component_status,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .delete(
            "/api/projects/{project_id}/components/{component_id}",
            remove_component,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
}

fn attach_member_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Join is JWT-only: public active projects, no project Admin grant.
        .post("/api/projects/{project_id}/join", join_project)
        .authenticated()
        // Member routes (project-scoped)
        .get("/api/projects/{project_id}/members", list_members)
        .authenticated()
        .with_permission_on(Permission::Read, "project")
        .get("/api/projects/{project_id}/members/{user_id}", get_member)
        .authenticated()
        .with_permission_on_param(Permission::Read, "project", "project_id")
        .post("/api/projects/{project_id}/members", add_member)
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .put(
            "/api/projects/{project_id}/members/{user_id}",
            update_member,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .delete(
            "/api/projects/{project_id}/members/{user_id}",
            remove_member,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
}

fn attach_permission_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Permission management routes (project-admin only)
        .post(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
            grant_permission,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .delete(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
            revoke_permission,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .post(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
            grant_permission_specific,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .delete(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
            revoke_permission_specific,
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
}

/// Create the Manifesto router under its bounded-context prefix.
pub fn create_prefixed_router(
    state: AppState,
    grant_snapshot_auth: Arc<UserIdExtractor>,
    runtime_origin_auth: RuntimeServiceOriginAuth,
    probe: Arc<ReadinessProbe>,
) -> Router {
    Router::new().nest(
        SERVICE_PREFIX,
        attach_ready(
            create_router(state, grant_snapshot_auth, runtime_origin_auth),
            probe,
        ),
    )
}

/// Create and start the application routes using the fluent builder API.
///
/// # Errors
///
/// Returns an error if the HTTP server cannot bind or stops with a failure.
pub async fn create_app_routes(
    state: AppState,
    grant_snapshot_auth: Arc<UserIdExtractor>,
    runtime_origin_auth: RuntimeServiceOriginAuth,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
) -> anyhow::Result<()> {
    rustycog::http::serve_router(
        create_prefixed_router(state, grant_snapshot_auth, runtime_origin_auth, probe),
        config,
    )
    .await
}
