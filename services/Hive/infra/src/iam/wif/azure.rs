//! Azure AD client-assertion WIF adapter (ADR-0307).

use super::map_wif_err;
use async_trait::async_trait;
use hive_configuration::AzureWorkloadConfig;
use hive_domain::port::service::{WorkloadCredential, WorkloadIdentity};
use rustycog::core::error::DomainError;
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
        AzureWifClient::new(AzureParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            tenant_id: &config.tenant_id,
            client_id: &config.client_id,
            scope: &config.scope,
        })
        .map(Self)
        .map_err(|err| map_wif_err(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for AzureWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the assertion cannot be read or token exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("Azure WIF client_assertion token");
        let secret = self.0.exchange().await.map_err(|err| map_wif_err(&err))?;
        Ok(WorkloadCredential { secret })
    }
}
