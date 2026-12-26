//! GCP STS token-exchange WIF adapter (ADR-0307).

use super::map_wif_err;
use async_trait::async_trait;
use hive_configuration::GcpWorkloadConfig;
use hive_domain::port::service::{WorkloadCredential, WorkloadIdentity};
use rustycog::core::error::DomainError;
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
        GcpWifClient::new(GcpParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            audience: &config.audience,
        })
        .map(Self)
        .map_err(|err| map_wif_err(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for GcpWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the subject token cannot be read or STS exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("GCP WIF token exchange");
        let secret = self.0.exchange().await.map_err(|err| map_wif_err(&err))?;
        Ok(WorkloadCredential { secret })
    }
}
