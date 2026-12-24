use super::{
    admit_principal, budget_refusal, decide, AuthzState, ExtAuthzConfig, ADMITTED_BROWSER_SESSION,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use rate_admission::{Admission, OperationPolicy, Service};
use uuid::Uuid;

const ISSUER: &str = "https://issuer.example.invalid";

fn budget() -> Admission {
    Admission::fixture(
        Service::ExtAuthz,
        OperationPolicy {
            read_limit: 1,
            write_limit: 1,
            challenge_limit: 1,
            ..Default::default()
        },
    )
}

fn no_principal(headers: &HeaderMap) {
    for name in [
        "x-principal-iss",
        "x-principal-sub",
        "x-principal-org",
        ADMITTED_BROWSER_SESSION,
        "x-envoy-auth-headers-to-remove",
    ] {
        assert!(!headers.contains_key(name));
    }
}

#[tokio::test]
async fn verified_decision_is_per_issuer_subject_and_operation() {
    let a = budget();
    let b = a.clone();
    let user = Uuid::from_u128(1);
    let neighbor = Uuid::from_u128(2);
    let (one, two) = tokio::join!(
        admit_principal(&a, &Method::GET, ISSUER, user),
        admit_principal(&b, &Method::GET, ISSUER, neighbor),
    );
    assert!(one.is_ok());
    assert!(two.is_ok());
    let error = admit_principal(&b, &Method::HEAD, ISSUER, user)
        .await
        .unwrap_err();
    let (status, headers) = budget_refusal(error);
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(headers["cache-control"], "no-store");
    no_principal(&headers);
    assert!((1..=60).contains(
        &headers["retry-after"]
            .to_str()
            .unwrap()
            .parse::<u32>()
            .unwrap()
    ));
    admit_principal(&a, &Method::POST, ISSUER, user)
        .await
        .unwrap();
    admit_principal(
        &b,
        &Method::GET,
        "https://independent.example.invalid",
        user,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn an_unavailable_budget_never_emits_verified_identity_or_retry_headers() {
    let down = Admission::unavailable_fixture(Service::ExtAuthz);
    let refused = admit_principal(&down, &Method::GET, ISSUER, Uuid::from_u128(1))
        .await
        .unwrap_err();
    let (status, headers) = budget_refusal(refused);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers["cache-control"], "no-store");
    assert!(!headers.contains_key("retry-after"));
    no_principal(&headers);
}

#[tokio::test]
async fn unauthenticated_check_cannot_debit_a_claimed_principal() {
    let shared = budget();
    let user = Uuid::from_u128(1);
    let config = ExtAuthzConfig {
        audience: "fixture".into(),
        jwks_url: "https://jwks.example.invalid/keys".into(),
        platform_issuer: "https://platform.example.invalid/iam".into(),
        ..Default::default()
    };
    let state = AuthzState::with_admission(config, shared.clone()).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("x-principal-iss", HeaderValue::from_static(ISSUER));
    headers.insert(
        "x-principal-sub",
        HeaderValue::from_str(&user.to_string()).unwrap(),
    );
    let (status, headers) = decide(&state, &Method::GET, headers).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    no_principal(&headers);
    admit_principal(&shared, &Method::GET, ISSUER, user)
        .await
        .unwrap();
}

#[test]
fn check_rejects_an_admission_client_for_a_different_service() {
    let config = ExtAuthzConfig {
        audience: "fixture".into(),
        jwks_url: "https://jwks.example.invalid/keys".into(),
        platform_issuer: "https://platform.example.invalid/iam".into(),
        ..Default::default()
    };
    let iam = Admission::fixture(Service::Iam, OperationPolicy::default());
    assert_eq!(
        AuthzState::with_admission(config, iam).err().as_deref(),
        Some("wrong admission service for Check")
    );
}

#[test]
fn check_rejects_missing_or_whitespace_platform_issuer() {
    for issuer in ["", " ", "https://iam.example/iam "] {
        let config = ExtAuthzConfig {
            audience: "fixture".into(),
            jwks_url: "https://jwks.example.invalid/keys".into(),
            platform_issuer: issuer.into(),
            ..Default::default()
        };
        assert_eq!(
            AuthzState::with_admission(config, budget())
                .err()
                .as_deref(),
            Some("EXT_AUTHZ_PLATFORM_ISSUER is required (fail-closed)")
        );
    }
}
