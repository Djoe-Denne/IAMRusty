//! Azure AD client-assertion WIF adapter (ADR-0307).

use super::wif_error;
use async_trait::async_trait;
use iam_configuration::AzureWorkloadConfig;
use iam_domain::error::DomainError;
use iam_domain::port::{WorkloadCredential, WorkloadIdentity};
use security_invariants::wif::{AzureParams, AzureWifClient};
use tracing::debug;

/// Exchanges a file-backed client assertion JWT for an Azure `access_token`.
pub struct AzureWif(AzureWifClient);

impl AzureWif {
    /// Build an Azure WIF adapter from validated config.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn new(config: &AzureWorkloadConfig) -> Result<Self, DomainError> {
        let params = AzureParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            tenant_id: &config.tenant_id,
            client_id: &config.client_id,
            scope: &config.scope,
        };
        AzureWifClient::new(params)
            .map(Self)
            .map_err(|err| wif_error(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for AzureWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the assertion cannot be read or token exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("IAM Azure WIF client_assertion token");
        Ok(WorkloadCredential {
            secret: self.0.exchange().await.map_err(|err| wif_error(&err))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AzureWif;
    use iam_configuration::AzureWorkloadConfig;
    use iam_domain::port::WorkloadIdentity;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn iam_azure_wif_resolves_access_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(r#"{"access_token":"iam-az"}"#),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let jwt = dir.path().join("az.jwt");
        std::fs::write(&jwt, "jwt").unwrap();
        let wif = AzureWif::new(&AzureWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt.to_string_lossy().into_owned(),
            tenant_id: "t".into(),
            client_id: "c".into(),
            scope: "s".into(),
        })
        .unwrap();
        assert_eq!(wif.resolve("k").await.unwrap().secret, "iam-az");
    }
}
