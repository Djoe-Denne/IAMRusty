use super::{rate_limit_auth, AuthRateLimitConfig, AuthRateLimiter, SecurityMode};
use crate::platform_user::{PlatformIssuer, PlatformUser};
use axum::{
    body::Body,
    extract::{ConnectInfo, Request},
    http::StatusCode,
    middleware,
    response::Response,
    routing::post,
    Extension, Router,
};
use rate_admission::{Admission, OperationPolicy, Service};
use rustycog::http::JwtPrincipal;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use tower::ServiceExt as _;
use uuid::Uuid;

const ISSUER: &str = "https://iam.example.invalid";
const CHANGE: &str = "/api/auth/password/reset-authenticated";
const ENROLL: &str = "/api/me/totp/enrollment";

fn protected(limiter: AuthRateLimiter) -> Router {
    let handle = post(|_: PlatformUser| async { StatusCode::NO_CONTENT });
    Router::new()
        .route(CHANGE, handle.clone())
        .route(ENROLL, handle)
        .layer(middleware::from_fn(rate_limit_auth))
        .layer(Extension(Arc::new(limiter)))
        .layer(Extension(PlatformIssuer::new(ISSUER.into()).unwrap()))
}

fn colleague(path: &str, subject: Uuid) -> Request {
    let mut request = Request::post(path).body(Body::empty()).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 20], 443))));
    request.extensions_mut().insert(JwtPrincipal {
        iss: ISSUER.into(),
        sub: subject,
        org: None,
    });
    request
}

fn assert_limited(response: &Response) {
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let delay: u32 = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&delay));
}

#[tokio::test]
async fn authenticated_colleagues_share_a_peer_but_keep_independent_account_caps() {
    let limiter = AuthRateLimiter::new(
        AuthRateLimitConfig {
            source_limit: 1,
            account_limit: 1,
            ..Default::default()
        },
        SecurityMode::IsolatedTest,
    )
    .unwrap();
    let app = protected(limiter);
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let (one, two) = tokio::join!(
        app.clone().oneshot(colleague(CHANGE, a)),
        app.clone().oneshot(colleague(ENROLL, b)),
    );
    assert_eq!(one.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(two.unwrap().status(), StatusCode::NO_CONTENT);
    assert_limited(&app.oneshot(colleague(ENROLL, a)).await.unwrap());
}

#[tokio::test]
async fn protected_mutations_require_platform_authority_before_account_debit() {
    let mut limiter = super::tests::limiter(8);
    limiter.config.account_limit = 1;
    let app = protected(limiter);
    let id = Uuid::from_u128(1);
    let mut absent = colleague(CHANGE, id);
    absent.extensions_mut().remove::<JwtPrincipal>();
    let mut wrong = colleague(CHANGE, id);
    wrong
        .extensions_mut()
        .get_mut::<JwtPrincipal>()
        .unwrap()
        .iss = "https://other.example.invalid".into();
    assert_eq!(
        app.clone().oneshot(absent).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone().oneshot(wrong).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut accepted = colleague(CHANGE, id);
    accepted
        .extensions_mut()
        .remove::<ConnectInfo<SocketAddr>>();
    assert_eq!(
        app.oneshot(accepted).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}

fn replica(admission: Admission) -> AuthRateLimiter {
    AuthRateLimiter::with_shared(
        AuthRateLimitConfig {
            account_limit: 1,
            subnet_limit: Some(2),
            browser_challenge_subnet_limit: Some(1),
            ..Default::default()
        },
        SecurityMode::Verified,
        || Ok(admission),
    )
    .unwrap()
}

fn recovery_router(limiter: AuthRateLimiter) -> Router {
    Router::new()
        .route(
            "/api/auth/password/reset-request",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .layer(middleware::from_fn(rate_limit_auth))
        .layer(Extension(Arc::new(limiter)))
}

fn recovery() -> Request {
    let mut request = Request::post("/api/auth/password/reset-request")
        .body(Body::from(r#"{"email":" One@Example.invalid "}"#))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 20], 443))));
    request
}

#[tokio::test]
async fn recovery_and_browser_permit_share_account_and_subnet_between_routers() {
    let shared = Admission::fixture(Service::Iam, OperationPolicy::default());
    let a = recovery_router(replica(shared.clone()));
    let b = replica(shared.clone());
    let c = replica(shared);
    assert_eq!(
        a.oneshot(recovery()).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let peer = IpAddr::from([198, 51, 100, 5]);
    assert!(matches!(
        b.admit_browser_password(peer, "one@example.invalid").await,
        Err(StatusCode::TOO_MANY_REQUESTS)
    ));
    let initial = b.concurrency.available_permits();
    let permit = b
        .admit_browser_password(IpAddr::from([192, 0, 2, 21]), "two@example.invalid")
        .await
        .unwrap();
    assert_eq!(b.concurrency.available_permits(), initial - 1);
    drop(permit);
    assert_eq!(b.concurrency.available_permits(), initial);
    assert!(matches!(
        c.admit_browser_password(IpAddr::from([192, 0, 2, 22]), "three@example.invalid")
            .await,
        Err(StatusCode::TOO_MANY_REQUESTS)
    ));
}

#[tokio::test]
async fn unavailable_shared_admission_stops_before_handlers_and_releases_permits() {
    let down = Admission::unavailable_fixture(Service::Iam);
    let limiter = replica(down.clone());
    let initial = limiter.concurrency.available_permits();
    assert!(matches!(
        limiter
            .admit_browser_password(IpAddr::from([192, 0, 2, 1]), "one@example.invalid")
            .await,
        Err(StatusCode::SERVICE_UNAVAILABLE)
    ));
    assert_eq!(limiter.concurrency.available_permits(), initial);
    let response = recovery_router(replica(down.clone()))
        .oneshot(recovery())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(!response.headers().contains_key("retry-after"));
    let mutation = protected(replica(down))
        .oneshot(colleague(ENROLL, Uuid::from_u128(2)))
        .await
        .unwrap();
    assert_eq!(mutation.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(mutation.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn account_cap_and_anonymous_challenges_are_shared_but_independent() {
    let shared = Admission::fixture(Service::Iam, OperationPolicy::default());
    let first = replica(shared.clone());
    let second = replica(shared);
    first
        .admit_anonymous_challenge(IpAddr::from([192, 0, 2, 1]))
        .await
        .unwrap();
    assert_eq!(
        second
            .admit_anonymous_challenge(IpAddr::from([192, 0, 2, 2]))
            .await,
        Err(StatusCode::TOO_MANY_REQUESTS),
    );
    let id = Uuid::from_u128(1);
    let first = protected(first);
    let second = protected(second);
    assert_eq!(
        first.oneshot(colleague(ENROLL, id)).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_limited(&second.clone().oneshot(colleague(CHANGE, id)).await.unwrap());
    let neighbor = second
        .oneshot(colleague(CHANGE, Uuid::from_u128(2)))
        .await
        .unwrap();
    assert_eq!(neighbor.status(), StatusCode::NO_CONTENT);
}

#[test]
fn subnet_limits_are_explicit_positive_and_never_implicitly_disable_admission() {
    for config in [
        AuthRateLimitConfig {
            subnet_limit: Some(0),
            ..Default::default()
        },
        AuthRateLimitConfig {
            browser_challenge_subnet_limit: Some(0),
            ..Default::default()
        },
    ] {
        assert!(AuthRateLimiter::new(config, SecurityMode::IsolatedTest).is_err());
    }
}

#[test]
fn all_non_test_profiles_require_the_iam_service_acl() {
    for mode in [SecurityMode::Verified, SecurityMode::LocalInsecure] {
        let missing = AuthRateLimiter::with_shared(AuthRateLimitConfig::default(), mode, || {
            Err("missing required Redis material")
        });
        assert_eq!(missing.err(), Some("missing required Redis material"));
        let wrong_role = AuthRateLimiter::with_shared(AuthRateLimitConfig::default(), mode, || {
            Ok(Admission::fixture(
                Service::ExtAuthz,
                OperationPolicy::default(),
            ))
        });
        assert!(wrong_role.is_err());
    }
}

#[tokio::test]
async fn sensitive_routes_keep_local_work_permits_even_without_a_source_budget() {
    let limiter = replica(Admission::fixture(Service::Iam, OperationPolicy::default()));
    let permits = limiter.concurrency.clone();
    let held = permits.clone().try_acquire_many_owned(8).unwrap();
    let app = protected(limiter);
    let id = Uuid::from_u128(31);
    assert_limited(&app.clone().oneshot(colleague(ENROLL, id)).await.unwrap());
    drop(held);
    let allowed = app.oneshot(colleague(ENROLL, id)).await.unwrap();
    assert_eq!(allowed.status(), StatusCode::NO_CONTENT);
    assert_eq!(permits.available_permits(), 8);
}

#[tokio::test]
async fn shared_admission_does_not_lock_out_unrelated_sources_after_local_bucket_cap() {
    let shared = Admission::fixture(Service::Iam, OperationPolicy::default());
    let limiter = AuthRateLimiter::with_shared(
        AuthRateLimitConfig {
            max_buckets: 2,
            source_limit: 5,
            subnet_limit: Some(10),
            account_limit: 5,
            browser_challenge_limit: 5,
            browser_challenge_subnet_limit: Some(10),
            ..Default::default()
        },
        SecurityMode::Verified,
        || Ok(shared),
    )
    .unwrap();
    assert!(limiter.has_shared_admission());
    for octet in 1_u8..=5 {
        let peer = IpAddr::from([198, 51, octet, 10]);
        limiter.admit_anonymous_challenge(peer).await.unwrap();
        let email = format!("user{octet}@example.invalid");
        limiter.admit_browser_password(peer, &email).await.unwrap();
        limiter
            .take_authenticated_account(ISSUER, Uuid::from_u128(u128::from(octet)))
            .await
            .unwrap();
    }
}
