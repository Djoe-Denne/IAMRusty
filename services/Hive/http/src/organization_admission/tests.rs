use super::*;
use axum::{body::Body, http::Request as HttpRequest, routing::get, Extension, Router};
use hive_application::organization_admission::OrganizationBudget;
use rustycog::{http::JwtPrincipal, permission::PrincipalPolicy};
use std::sync::{Arc, Mutex};
use tower::ServiceExt as _;

const ISSUER: &str = "https://platform.example/iam";
const ROUTE: &str = "/api/organizations/{organization_id}/members/{user_id}";

#[derive(Default)]
struct Decisions {
    calls: Mutex<Vec<(Uuid, Operation)>>,
    refusal: Option<Refusal>,
}

#[async_trait::async_trait]
impl OrganizationBudget for Decisions {
    async fn charge(&self, id: Uuid, operation: Operation) -> Result<(), Refusal> {
        self.calls.lock().unwrap().push((id, operation));
        self.refusal.map_or(Ok(()), Err)
    }
}

fn request(method: Method, org: Uuid, member: Uuid) -> HttpRequest<Body> {
    HttpRequest::builder()
        .method(method)
        .uri(format!("/api/organizations/{org}/members/{member}"))
        .extension(Arc::new(PrincipalPolicy::new(ISSUER, false).unwrap()))
        .extension(JwtPrincipal {
            iss: ISSUER.into(),
            sub: Uuid::from_u128(77),
            org: None,
        })
        .body(Body::empty())
        .unwrap()
}

fn app(decisions: Arc<Decisions>) -> Router {
    let response = || async { StatusCode::NO_CONTENT };
    let budget: SharedBudget = decisions;
    Router::new()
        .route(ROUTE, scoped(get(response).patch(response)))
        .layer(Extension(budget))
}

#[tokio::test]
async fn nested_methods_bind_the_authorized_parent_once_and_never_the_member() {
    let decisions = Arc::new(Decisions::default());
    let router = app(decisions.clone());
    let org = Uuid::from_u128(1);
    for (method, child) in [(Method::GET, 2), (Method::HEAD, 3), (Method::PATCH, 4)] {
        let response = router
            .clone()
            .oneshot(request(method, org, Uuid::from_u128(child)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(
        *decisions.calls.lock().unwrap(),
        [
            (org, Operation::Read),
            (org, Operation::Read),
            (org, Operation::Write)
        ]
    );
}

#[tokio::test]
async fn missing_identity_and_outer_permission_refusal_do_not_spend_quota() {
    let decisions = Arc::new(Decisions::default());
    let router = app(decisions.clone());
    let make = || request(Method::GET, Uuid::from_u128(1), Uuid::from_u128(2));
    let mut missing = make();
    missing.extensions_mut().remove::<JwtPrincipal>();
    let response = router.clone().oneshot(missing).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let denied = router.route_layer(axum::middleware::from_fn(
        |_: axum::extract::Request, _: axum::middleware::Next| async { StatusCode::FORBIDDEN },
    ));
    assert_eq!(
        denied.oneshot(make()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert!(decisions.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_denied_budget_never_calls_the_handler_or_returns_unbounded_retry() {
    for (refusal, status, delay) in [
        (
            Refusal::Exhausted(999),
            StatusCode::TOO_MANY_REQUESTS,
            Some("60"),
        ),
        (Refusal::Unavailable, StatusCode::SERVICE_UNAVAILABLE, None),
        (Refusal::Missing, StatusCode::NOT_FOUND, None),
    ] {
        let budget: SharedBudget = Arc::new(Decisions {
            refusal: Some(refusal),
            ..Default::default()
        });
        let route = scoped(get(unreachable_handler));
        let result = Router::new()
            .route(ROUTE, route)
            .layer(Extension(budget))
            .oneshot(request(Method::GET, Uuid::from_u128(1), Uuid::from_u128(2)))
            .await
            .unwrap();
        assert_eq!(result.status(), status);
        assert_eq!(result.headers()["cache-control"], "no-store");
        assert_eq!(
            result
                .headers()
                .get("retry-after")
                .map(|v| v.to_str().unwrap()),
            delay
        );
    }
}

async fn unreachable_handler() -> StatusCode {
    panic!("business handler entered")
}
