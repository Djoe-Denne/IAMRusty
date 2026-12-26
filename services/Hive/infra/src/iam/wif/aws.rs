//! AWS STS `AssumeRoleWithWebIdentity` WIF adapter (ADR-0307).

use super::map_wif_err;
use async_trait::async_trait;
use hive_configuration::AwsWorkloadConfig;
use hive_domain::port::service::{WorkloadCredential, WorkloadIdentity};
use rustycog::core::error::DomainError;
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
        AwsWifClient::new(AwsParams {
            token_url: &config.token_url,
            subject_token_file: &config.subject_token_file,
            role_arn: &config.role_arn,
            role_session_name: &config.role_session_name,
            audience: &config.audience,
        })
        .map(Self)
        .map_err(|err| map_wif_err(&err))
    }
}

#[async_trait]
impl WorkloadIdentity for AwsWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the subject token cannot be read or STS exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        debug!("AWS WIF AssumeRoleWithWebIdentity");
        let secret = self.0.exchange().await.map_err(|err| map_wif_err(&err))?;
        Ok(WorkloadCredential { secret })
    }
}
