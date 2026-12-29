pub mod account_lifecycle;
pub mod bindings;
pub mod components;
pub mod members;
pub mod projects;
pub mod runtime_control;

pub use bindings::*;
pub use components::*;
pub use members::*;
pub use projects::*;

/// Only explicitly public-read handlers use this view. A foreign principal is
/// retained for audit but never enters UUID-only membership/admin lookups.
/// The application still requires Public+Active when the local UUID is None;
/// the outer permission guard has already checked the exact authenticated
/// subject, and its denials never reach this function.
fn public_read_identity(
    caller: &rustycog::http::OptionalAuthPrincipal,
) -> (Option<uuid::Uuid>, rustycog::command::CommandContext) {
    let mut context = rustycog::command::CommandContext::new();
    let Some(actor) = &caller.principal else {
        return (None, context);
    };
    context = context
        .with_metadata("principal_issuer".into(), actor.principal.issuer.clone())
        .with_metadata(
            "principal_subject".into(),
            actor.principal.subject.to_string(),
        );
    match actor.platform_user_id() {
        Ok(user_id) => (Some(user_id), context.with_user_id(user_id)),
        Err(_) => (
            None,
            context.with_metadata("public_read_only".into(), "true".into()),
        ),
    }
}

#[cfg(test)]
mod principal_tests {
    use super::*;
    use axum::{extract::FromRequestParts, http::Request};
    use rustycog::http::{JwtPrincipal, OptionalAuthPrincipal};
    use rustycog::permission::PrincipalPolicy;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn public_read_keeps_foreign_authority_out_of_uuid_only_branches() {
        let policy = Arc::new(PrincipalPolicy::new("https://platform.example/iam", false).unwrap());
        let subject = Uuid::new_v4();
        for issuer in [
            None,
            Some("https://platform.example/iam"),
            Some("https://org.example/iam"),
        ] {
            let (mut parts, ()) = Request::new(()).into_parts();
            if let Some(issuer) = issuer {
                parts.extensions.insert(JwtPrincipal {
                    iss: issuer.into(),
                    sub: subject,
                    org: None,
                });
                parts.extensions.insert(policy.clone());
            }
            let caller = OptionalAuthPrincipal::from_request_parts(&mut parts, &())
                .await
                .unwrap();
            let (local_user, context) = public_read_identity(&caller);
            match issuer {
                Some("https://platform.example/iam") => {
                    assert_eq!(local_user, Some(subject));
                    assert_eq!(context.user_id, Some(subject));
                }
                Some(issuer) => {
                    assert_eq!(
                        local_user, None,
                        "never call UUID membership/admin branches for a foreign authority"
                    );
                    assert_eq!(context.user_id, None);
                    assert_eq!(context.metadata["principal_issuer"], issuer);
                    assert_eq!(context.metadata["public_read_only"], "true");
                }
                None => {
                    assert_eq!(local_user, None);
                    assert_eq!(context.user_id, None);
                }
            }
        }
    }
}

#[cfg(test)]
mod no_content_tests {
    use super::{
        delete_project, remove_component, remove_member, revoke_permission,
        revoke_permission_specific,
    };
    use axum::{
        body::{to_bytes, Body},
        http::{header, Method, Request, StatusCode},
        routing::delete,
        Router,
    };
    use manifesto_application::{
        DeleteProjectCommand, RemoveComponentCommand, RemoveMemberCommand, RevokePermissionCommand,
    };
    use rustycog::{
        command::{
            Command, CommandError, CommandErrorMapper, CommandHandler, CommandRegistry,
            GenericCommandService,
        },
        config::AuthConfig,
        core::error::DomainError,
        http::{AppState, JwtPrincipal, UserIdExtractor},
        permission::{Permission, PermissionChecker, PrincipalPolicy, ResourceRef, Subject},
    };
    use std::sync::Arc;
    use tower::ServiceExt as _;
    use uuid::Uuid;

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

    struct AcceptCommand;

    #[async_trait::async_trait]
    impl<C> CommandHandler<C> for AcceptCommand
    where
        C: Command<Result = ()> + 'static,
    {
        async fn handle(&self, _: C) -> Result<(), CommandError> {
            Ok(())
        }
    }

    struct AcceptMapper;

    impl CommandErrorMapper for AcceptMapper {
        fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
            CommandError::infrastructure("test", error.to_string())
        }
    }

    fn accept_registry() -> CommandRegistry {
        let handler = Arc::new(AcceptCommand);
        let mapper: Arc<dyn CommandErrorMapper> = Arc::new(AcceptMapper);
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
    async fn no_content_delete_handlers_omit_body_and_content_type() {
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
            .route("/api/projects/{project_id}", delete(delete_project))
            .route(
                "/api/projects/{project_id}/components/{component_id}",
                delete(remove_component),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}",
                delete(remove_member),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}/permissions/{resource}",
                delete(revoke_permission),
            )
            .route(
                "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
                delete(revoke_permission_specific),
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
