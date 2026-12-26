//! AWS STS `AssumeRoleWithWebIdentity` WIF adapter (ADR-0307).

use super::wif_error;
use async_trait::async_trait;
use iam_configuration::AwsWorkloadConfig;
use iam_domain::error::DomainError;
use iam_domain::port::{WorkloadCredential, WorkloadIdentity};
use security_invariants::wif::{AwsParams, AwsWifClient};
use tracing::debug;

/// Exchanges a file-backed OIDC JWT for an AWS STS `SessionToken`.
pub struct AwsWif(AwsWifClient);

impl AwsWif {
    /// Build an AWS WIF adapter from validated config.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn new(config: &AwsWorkloadConfig) -> Result<Self, DomainError> {
        let params = AwsParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            role_arn: &config.role_arn,
            role_session_name: &config.role_session_name,
            audience: &config.audience,
        };
        AwsWifClient::new(params)
            .map(Self)
            .map_err(|err| wif_error(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for AwsWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the subject token cannot be read or STS exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("IAM AWS WIF AssumeRoleWithWebIdentity");
        Ok(WorkloadCredential {
            secret: self.0.exchange().await.map_err(|err| wif_error(&err))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AwsWif;
    use iam_configuration::AwsWorkloadConfig;
    use iam_domain::port::WorkloadIdentity;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn iam_aws_wif_resolves_session_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("<R><SessionToken>iam-aws</SessionToken></R>"),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let jwt = dir.path().join("aws.jwt");
        std::fs::write(&jwt, "jwt").unwrap();
        let wif = AwsWif::new(&AwsWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt.to_string_lossy().into_owned(),
            role_arn: "arn:r".into(),
            role_session_name: "s".into(),
            audience: "aud".into(),
        })
        .unwrap();
        assert_eq!(wif.resolve("k").await.unwrap().secret, "iam-aws");
    }
}
