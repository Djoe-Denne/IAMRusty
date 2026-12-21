use super::*;
use axum::{
    body::Body,
    http::Request as HttpRequest,
    routing::{get, put},
    Extension, Router,
};
use manifesto_application::organization_budget::OrganizationBudget;
use rustycog::{http::JwtPrincipal, permission::PrincipalPolicy};
use std::sync::{Arc, Mutex};
use tower::ServiceExt as _;

const ISSUER: &str = "https://platform.example/iam";
const PROJECT: Uuid = Uuid::from_u128(11);
const COMPONENT: Uuid = Uuid::from_u128(12);
const MEMBER: Uuid = Uuid::from_u128(13);

#[derive(Default)]
struct Decisions {
    requests: Mutex<Vec<(Scope, Operation)>>,
    refusal: Option<Refusal>,
}

#[async_trait::async_trait]
impl OrganizationBudget for Decisions {
    async fn charge(&self, scope: Scope, operation: Operation) -> Result<(), Refusal> {
        self.requests.lock().unwrap().push((scope, operation));
        self.refusal.map_or(Ok(()), Err)
    }
}

fn request(method: Method, suffix: &str, issuer: Option<&str>) -> HttpRequest<Body> {
    let mut request = HttpRequest::builder()
        .method(method)
        .uri(format!("/api/projects/{PROJECT}/{suffix}"))
        .body(Body::empty())
        .unwrap();
    if let Some(issuer) = issuer {
        request.extensions_mut().insert(JwtPrincipal {
            iss: issuer.into(),
            sub: Uuid::from_u128(44),
            org: None,
        });
        request
            .extensions_mut()
            .insert(Arc::new(PrincipalPolicy::new(ISSUER, false).unwrap()));
    }
    request
}

fn router(budget: SharedBudget) -> Router {
    let work = || async { StatusCode::NO_CONTENT };
    Router::new()
        .route(
            "/api/projects/{project_id}/components/{component_id}",
            optional_read(get(work)),
        )
        .route(
            "/api/projects/{project_id}/bindings/{component_id}/consents",
            scoped(put(work)),
        )
        .route(
            "/api/projects/{project_id}/members/{user_id}/permissions/{resource}/{resource_id}",
            scoped(axum::routing::delete(work)),
        )
        .layer(Extension(budget))
}

#[tokio::test]
async fn optional_reads_skip_only_anonymous_users_and_keep_foreign_authority() {
    let decisions = Arc::new(Decisions::default());
    let app = router(decisions.clone());
    let path = format!("components/{COMPONENT}");
    for issuer in [None, Some(ISSUER), Some("https://org.example/iam")] {
        let response = app
            .clone()
            .oneshot(request(Method::GET, &path, issuer))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(
        *decisions.requests.lock().unwrap(),
        [(Scope::Project(PROJECT), Operation::Read); 2]
    );
}

#[tokio::test]
async fn nested_operations_resolve_only_the_project_after_platform_budget() {
    let decisions = Arc::new(Decisions::default());
    let app = router(decisions.clone());
    for (method, suffix) in [
        (Method::PUT, format!("bindings/{COMPONENT}/consents")),
        (
            Method::DELETE,
            format!("members/{MEMBER}/permissions/component/{COMPONENT}"),
        ),
    ] {
        let wrong = request(method.clone(), &suffix, Some("https://org.example/iam"));
        assert_eq!(
            app.clone().oneshot(wrong).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let valid = request(method, &suffix, Some(ISSUER));
        assert_eq!(
            app.clone().oneshot(valid).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        *decisions.requests.lock().unwrap(),
        [(Scope::Project(PROJECT), Operation::Write); 2]
    );
}

#[tokio::test]
async fn owner_lookup_failure_or_exhaustion_stops_an_admitted_read() {
    for (refusal, status) in [
        (Refusal::Missing, StatusCode::NOT_FOUND),
        (Refusal::Unavailable, StatusCode::SERVICE_UNAVAILABLE),
        (Refusal::Exhausted(4), StatusCode::TOO_MANY_REQUESTS),
    ] {
        let app = router(Arc::new(Decisions {
            refusal: Some(refusal),
            ..Default::default()
        }));
        let req = request(
            Method::GET,
            &format!("components/{COMPONENT}"),
            Some(ISSUER),
        );
        let reply = app.oneshot(req).await.unwrap();
        assert_eq!(reply.status(), status);
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(reply.headers()["retry-after"], "4");
        } else {
            assert!(!reply.headers().contains_key("retry-after"));
        }
    }
}
