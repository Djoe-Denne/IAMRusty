//! Platform users authenticate to resource services through browser admission.

use rustycog::{
    config::AuthConfig,
    http::{
        SessionLivenessChecker, SessionLivenessError, SessionLivenessOutcome, SessionLivenessQuery,
        UserIdExtractor,
    },
};
use std::sync::Arc;

/// Bind ordinary JWT verification to the current issuer policy. Dedicated
/// workload verifiers must use their own configuration instead.
#[must_use]
pub fn resource_auth_config(mut config: AuthConfig) -> AuthConfig {
    config.jwt.issuer.clone_from(&config.jwt.platform_issuer);
    config.jwt.allow_historical_platform_issuer = Some(false);
    config.session_liveness = Default::default();
    config
}

/// Refuse verified platform-user bearer credentials in direct and embedded
/// routers. Trusted gateway principals do not pass through bearer liveness.
#[must_use]
pub fn retire_platform_user_bearer(extractor: UserIdExtractor) -> UserIdExtractor {
    extractor.with_session_liveness_checker(Arc::new(RetiredPlatformUserBearer))
}

struct RetiredPlatformUserBearer;

#[async_trait::async_trait]
impl SessionLivenessChecker for RetiredPlatformUserBearer {
    async fn check(
        &self,
        _: &SessionLivenessQuery,
    ) -> Result<SessionLivenessOutcome, SessionLivenessError> {
        Err(SessionLivenessError::Revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
        middleware,
        routing::get,
        Router,
    };
    use jsonwebtoken::{encode, EncodingKey, Header};
    use rustycog::{
        config::JwtAuthConfig,
        http::{auth_middleware, optional_auth_middleware, JwtPrincipal},
    };
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tower::ServiceExt;
    use uuid::Uuid;

    const ISSUER: &str = "https://iam.example.invalid/iam";
    const SECRET: &str = "local-test-key-platform-bearer-retirement";

    fn auth_config() -> AuthConfig {
        resource_auth_config(AuthConfig {
            jwt: JwtAuthConfig {
                platform_issuer: Some(ISSUER.to_owned()),
                issuer: Some("iamrusty".to_owned()),
                allow_historical_platform_issuer: Some(true),
                hs256_secret: Some(SECRET.to_owned()),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn resource_policy_refuses_only_the_platform_bearer_principal() {
        let config = auth_config();
        assert_eq!(config.jwt.issuer.as_deref(), Some(ISSUER));
        assert_eq!(config.jwt.allow_historical_platform_issuer, Some(false));
        let verifier = retire_platform_user_bearer(UserIdExtractor::new(config).unwrap());
        let user = JwtPrincipal {
            iss: ISSUER.to_owned(),
            sub: Uuid::new_v4(),
            org: None,
        };
        assert!(matches!(
            verifier.check_session_liveness(&user, None).await,
            Err(SessionLivenessError::Revoked)
        ));
        let organization_member = JwtPrincipal {
            iss: "https://org.example.invalid".to_owned(),
            org: Some(Uuid::new_v4().to_string()),
            ..user
        };
        assert!(verifier
            .check_session_liveness(&organization_member, None)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn valid_platform_bearer_is_not_admitted_by_direct_or_nested_routes() {
        let verifier = Arc::new(retire_platform_user_bearer(
            UserIdExtractor::new(auth_config()).unwrap(),
        ));
        let required = get(|| async { StatusCode::NO_CONTENT }).layer(
            middleware::from_fn_with_state(verifier.clone(), auth_middleware),
        );
        let optional = get(|| async { StatusCode::NO_CONTENT }).layer(
            middleware::from_fn_with_state(verifier.clone(), optional_auth_middleware),
        );
        let router = Router::new()
            .route("/required", required.clone())
            .route("/optional", optional.clone())
            .nest(
                "/iam",
                Router::new()
                    .route("/required", required)
                    .route("/optional", optional),
            );
        let subject = Uuid::new_v4();
        let issued_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let token = encode(
            &Header::default(),
            &json!({
                "iss": ISSUER, "sub": subject, "iat": issued_at,
                "exp": issued_at + 60, "jti": Uuid::new_v4(), "auth_epoch": "0"
            }),
            &EncodingKey::from_secret(SECRET.as_bytes()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            verifier
                .extract_verified_principal(&token)
                .await
                .unwrap()
                .principal
                .sub,
            subject
        );
        for path in ["/required", "/optional", "/iam/required", "/iam/optional"] {
            let request = Request::builder()
                .uri(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(request).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let guest = Request::builder()
            .uri("/optional")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(guest).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
    }
}
