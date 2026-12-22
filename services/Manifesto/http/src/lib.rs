use axum::{
    extract::DefaultBodyLimit,
    middleware,
    routing::{delete, get, patch, post, put},
    Extension, Router,
};
use manifesto_application::organization_budget::SharedBudget;
use organization_budget::{optional_read, scoped};
use readiness::{attach_ready, ReadinessProbe};
use rustycog::config::ServerConfig;
use rustycog::http::{auth_middleware, AppState, RouteBuilder, UserIdExtractor};
use rustycog::permission::Permission;
use std::sync::Arc;

pub mod error;
pub mod handlers;
mod organization_budget;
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
/// wired into `AppState`. The inner budget layers resolve the project
/// owner after permission checks. Creation, joining and transfer resolve
/// their eligible owner inside the use case. Collections and private
/// workload routes have no organization debit here.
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
        .route(
            "/api/projects/{project_id}",
            optional_read(get(get_project)),
        )
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        .route(
            "/api/projects/{project_id}/details",
            optional_read(get(get_project_detail)),
        )
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        // Consent write stays IAM + project Admin. Snapshot GET is merged below.
        .route(
            "/api/projects/{project_id}/bindings/{component_id}/consents",
            scoped(put(upsert_binding_consent)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        // Authenticated project routes
        .post("/api/projects", create_project)
        .authenticated()
        .route(
            "/api/projects/{project_id}/private-content",
            scoped(post(private_project_content)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Write, "project", "project_id")
        .route("/api/projects/{project_id}", scoped(put(update_project)))
        .authenticated()
        .with_permission_on(Permission::Write, "project")
        .route("/api/projects/{project_id}", scoped(delete(delete_project)))
        .authenticated()
        .with_permission_on(Permission::Owner, "project")
        .route(
            "/api/projects/{project_id}/publish",
            scoped(post(publish_project)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .route(
            "/api/projects/{project_id}/archive",
            scoped(post(archive_project)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .route(
            "/api/projects/{project_id}/suspend",
            scoped(post(suspend_project)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .route(
            "/api/projects/{project_id}/resume",
            scoped(post(resume_project)),
        )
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
        .route(
            "/api/projects/{project_id}/components",
            optional_read(get(list_components)),
        )
        .might_be_authenticated()
        .with_permission_on(Permission::Read, "project")
        .route(
            "/api/projects/{project_id}/components/{component_id}",
            optional_read(get(get_component)),
        )
        .might_be_authenticated()
        .with_permission_on_param(Permission::Read, "project", "project_id")
        .route(
            "/api/projects/{project_id}/components",
            scoped(post(add_component)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .route(
            "/api/projects/{project_id}/components/{component_id}",
            scoped(patch(update_component_status)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .route(
            "/api/projects/{project_id}/components/{component_id}",
            scoped(delete(remove_component)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
}

fn attach_member_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Join checks public/active eligibility before charging in the use case.
        .post("/api/projects/{project_id}/join", join_project)
        .authenticated()
        // Member routes (project-scoped)
        .route(
            "/api/projects/{project_id}/members",
            scoped(get(list_members)),
        )
        .authenticated()
        .with_permission_on(Permission::Read, "project")
        .route(
            "/api/projects/{project_id}/members/{user_id}",
            scoped(get(get_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Read, "project", "project_id")
        .route(
            "/api/projects/{project_id}/members",
            scoped(post(add_member)),
        )
        .authenticated()
        .with_permission_on(Permission::Admin, "project")
        .route(
            "/api/projects/{project_id}/members/{user_id}",
            scoped(put(update_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .route(
            "/api/projects/{project_id}/members/{user_id}",
            scoped(delete(remove_member)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
}

fn attach_permission_routes(builder: RouteBuilder) -> RouteBuilder {
    builder
        // Permission management routes (project-admin only)
        .route(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
            scoped(post(grant_permission)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .route(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
            scoped(delete(revoke_permission)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .route(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
            scoped(post(grant_permission_specific)),
        )
        .authenticated()
        .with_permission_on_param(Permission::Admin, "project", "project_id")
        .route(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
            scoped(delete(revoke_permission_specific)),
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
    budget: SharedBudget,
) -> anyhow::Result<()> {
    create_app_routes_with_private(
        state,
        grant_snapshot_auth,
        runtime_origin_auth,
        config,
        probe,
        budget,
        None,
    )
    .await
}

/// Start Manifesto HTTP routes with optional private mTLS-only routes.
///
/// # Errors
/// Refuses private routes when client certificate verification is disabled.
pub async fn create_app_routes_with_private(
    state: AppState,
    grant_snapshot_auth: Arc<UserIdExtractor>,
    runtime_origin_auth: RuntimeServiceOriginAuth,
    config: ServerConfig,
    probe: Arc<ReadinessProbe>,
    budget: SharedBudget,
    private_routes: Option<Router>,
) -> anyhow::Result<()> {
    let mut router = create_prefixed_router(state, grant_snapshot_auth, runtime_origin_auth, probe)
        .layer(Extension(budget));
    if let Some(extra) = private_routes {
        anyhow::ensure!(
            config.tls_enabled
                && config.tls_require_client_cert
                && !config.tls_client_ca_path.trim().is_empty(),
            "Private authorization routes require verified TLS client certificates"
        );
        router = router.merge(extra);
    }
    rustycog::http::serve_router(router, config).await
}

#[cfg(test)]
mod private_route_tests {
    use super::{create_app_routes_with_private, RejectRuntimeServiceOrigin};
    use axum::Router;
    use manifesto_application::organization_budget::{
        Operation, OrganizationBudget, Refusal, Scope,
    };
    use readiness::ReadinessProbe;
    use rustycog::{
        command::{CommandRegistry, GenericCommandService},
        config::{AuthConfig, ServerConfig},
        core::error::DomainError,
        http::{AppState, UserIdExtractor},
        permission::{Permission, PermissionChecker, ResourceRef, Subject},
    };
    use std::sync::Arc;

    struct DenyAll;

    #[async_trait::async_trait]
    impl PermissionChecker for DenyAll {
        async fn check(
            &self,
            _: Subject,
            _: Permission,
            _: ResourceRef,
        ) -> Result<bool, DomainError> {
            Ok(false)
        }
    }

    struct AllowBudget;

    #[async_trait::async_trait]
    impl OrganizationBudget for AllowBudget {
        async fn charge(&self, _: Scope, _: Operation) -> Result<(), Refusal> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn private_routes_require_verified_client_certificates() {
        let mut auth = AuthConfig::default();
        auth.jwt.hs256_secret = Some("fixture-only-key".into());
        auth.jwt.platform_issuer = Some("https://platform.example/iam".into());
        auth.jwt.allow_historical_platform_issuer = Some(false);
        let extractor = UserIdExtractor::new(auth).unwrap();
        let state = AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(CommandRegistry::new()))),
            extractor.clone(),
            Arc::new(DenyAll),
        );
        let probe = Arc::new(ReadinessProbe::new("manifesto"));
        let budget: Arc<dyn OrganizationBudget> = Arc::new(AllowBudget);
        let config = ServerConfig {
            tls_enabled: false,
            ..ServerConfig::default()
        };
        let err = create_app_routes_with_private(
            state.clone(),
            Arc::new(extractor.clone()),
            Arc::new(RejectRuntimeServiceOrigin),
            config,
            probe.clone(),
            budget.clone(),
            Some(Router::new()),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("TLS client certificates"));

        let no_ca = ServerConfig {
            tls_enabled: true,
            tls_require_client_cert: true,
            tls_client_ca_path: "   ".into(),
            ..ServerConfig::default()
        };
        assert!(create_app_routes_with_private(
            state,
            Arc::new(extractor),
            Arc::new(RejectRuntimeServiceOrigin),
            no_ca,
            probe,
            budget,
            Some(Router::new()),
        )
        .await
        .is_err());
    }

    struct AcceptCommand;

    #[async_trait::async_trait]
    impl<C> rustycog::command::CommandHandler<C> for AcceptCommand
    where
        C: rustycog::command::Command<Result = ()> + 'static,
    {
        async fn handle(&self, _: C) -> Result<(), rustycog::command::CommandError> {
            Ok(())
        }
    }

    struct AcceptMapper;

    impl rustycog::command::CommandErrorMapper for AcceptMapper {
        fn map_error(
            &self,
            error: Box<dyn std::error::Error + Send + Sync>,
        ) -> rustycog::command::CommandError {
            rustycog::command::CommandError::infrastructure("test", error.to_string())
        }
    }

    fn accept_registry() -> CommandRegistry {
        use manifesto_application::{
            DeleteProjectCommand, RemoveComponentCommand, RemoveMemberCommand,
            RevokePermissionCommand,
        };
        let handler = Arc::new(AcceptCommand);
        let mapper: Arc<dyn rustycog::command::CommandErrorMapper> = Arc::new(AcceptMapper);
        let mut registry = CommandRegistry::new();
        registry.register::<RemoveMemberCommand, _>(
            "remove_member".into(),
            handler.clone(),
            mapper.clone(),
        );
        registry.register::<RevokePermissionCommand, _>(
            "revoke_permission".into(),
            handler.clone(),
            mapper.clone(),
        );
        registry.register::<DeleteProjectCommand, _>(
            "delete_project".into(),
            handler.clone(),
            mapper.clone(),
        );
        registry.register::<RemoveComponentCommand, _>("remove_component".into(), handler, mapper);
        registry
    }

    #[tokio::test]
    async fn no_content_delete_handlers_omit_body_and_content_headers() {
        use axum::{
            body::{to_bytes, Body},
            http::{header, Method, Request, StatusCode},
            routing::delete,
        };
        use rustycog::{http::JwtPrincipal, permission::PrincipalPolicy};
        use tower::ServiceExt as _;
        use uuid::Uuid;

        let mut auth = AuthConfig::default();
        auth.jwt.hs256_secret = Some("fixture-only-key".into());
        auth.jwt.platform_issuer = Some("https://platform.example/iam".into());
        auth.jwt.allow_historical_platform_issuer = Some(false);
        let extractor = UserIdExtractor::new(auth).unwrap();
        let state = AppState::new(
            Arc::new(GenericCommandService::new(Arc::new(accept_registry()))),
            extractor,
            Arc::new(DenyAll),
        );
        let app = Router::new()
            .route(
                "/api/projects/{project_id}",
                delete(crate::handlers::delete_project),
            )
            .route(
                "/api/projects/{project_id}/components/{component_id}",
                delete(crate::handlers::remove_component),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}",
                delete(crate::handlers::remove_member),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
                delete(crate::handlers::revoke_permission),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
                delete(crate::handlers::revoke_permission_specific),
            )
            .with_state(state);

        let project = Uuid::new_v4();
        let user = Uuid::new_v4();
        let component = Uuid::new_v4();
        let policy = Arc::new(PrincipalPolicy::new("https://platform.example/iam", false).unwrap());
        let paths = [
            format!("/api/projects/{project}"),
            format!("/api/projects/{project}/components/{component}"),
            format!("/api/projects/{project}/members/{user}"),
            format!("/api/projects/{project}/members/{user}/permissions/project"),
            format!("/api/projects/{project}/members/{user}/permissions/component/{component}"),
        ];
        for path in paths {
            let mut req = Request::builder()
                .method(Method::DELETE)
                .uri(&path)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut().insert(JwtPrincipal {
                iss: "https://platform.example/iam".into(),
                sub: Uuid::new_v4(),
                org: None,
            });
            req.extensions_mut().insert(policy.clone());
            let resp = app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::NO_CONTENT, "path={path}");
            assert!(!resp.headers().contains_key(header::CONTENT_TYPE));
            let body = to_bytes(resp.into_body(), 1024).await.unwrap();
            assert!(body.is_empty(), "path={path}");
        }
    }
}
