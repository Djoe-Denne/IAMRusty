//! GCP STS token-exchange WIF adapter (ADR-0307).

use super::wif_error;
use async_trait::async_trait;
use iam_configuration::GcpWorkloadConfig;
use iam_domain::error::DomainError;
use iam_domain::port::{WorkloadCredential, WorkloadIdentity};
use security_invariants::wif::{GcpParams, GcpWifClient};
use tracing::debug;

/// Exchanges a file-backed OIDC JWT for a GCP `access_token`.
pub struct GcpWif(GcpWifClient);

impl GcpWif {
    /// Build a GCP WIF adapter from validated config.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn new(config: &GcpWorkloadConfig) -> Result<Self, DomainError> {
        let params = GcpParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            audience: &config.audience,
        };
        GcpWifClient::new(params)
            .map(Self)
            .map_err(|err| wif_error(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for GcpWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the subject token cannot be read or STS exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("IAM GCP WIF token exchange");
        Ok(WorkloadCredential {
            secret: self.0.exchange().await.map_err(|err| wif_error(&err))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::GcpWif;
    use iam_configuration::GcpWorkloadConfig;
    use iam_domain::port::WorkloadIdentity;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn iam_gcp_wif_resolves_access_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(r#"{"access_token":"iam-gcp"}"#),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let jwt = dir.path().join("gcp.jwt");
        std::fs::write(&jwt, "jwt").unwrap();
        let wif = GcpWif::new(&GcpWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt.to_string_lossy().into_owned(),
            audience: "aud".into(),
        })
        .unwrap();
        assert_eq!(wif.resolve("k").await.unwrap().secret, "iam-gcp");
    }
}
