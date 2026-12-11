//! Platform users authenticate to resource services through browser admission.

use rustycog::{
    config::{AuthConfig, SessionLivenessConfig},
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
    config.session_liveness = SessionLivenessConfig::default();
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
    use rustycog::{config::JwtAuthConfig, http::JwtPrincipal};
    use uuid::Uuid;

    #[tokio::test]
    async fn resource_policy_keeps_organization_principals() {
        let platform_issuer = "https://iam.example.invalid/iam";
        let config = resource_auth_config(AuthConfig {
            jwt: JwtAuthConfig {
                platform_issuer: Some(platform_issuer.to_owned()),
                allow_historical_platform_issuer: Some(false),
                jwks_url: Some("https://iam.example.invalid/iam/.well-known/jwks.json".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        });
        let verifier = retire_platform_user_bearer(UserIdExtractor::new(config).unwrap());
        let organization_member = JwtPrincipal {
            iss: "https://org.example.invalid".to_owned(),
            sub: Uuid::new_v4(),
            org: Some(Uuid::new_v4().to_string()),
        };
        assert!(verifier
            .check_session_liveness(&organization_member, None)
            .await
            .is_ok());
    }
}
