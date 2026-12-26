//! OIDC Workload Identity Federation adapters (ADR-0307).
//!
//! Delegates hardened transport, URL validation, and cloud token exchange to
//! `security_invariants::wif`, keeping only IAM domain trait wiring here.

mod aws;
mod azure;
mod gcp;

pub use aws::AwsWif;
pub use azure::AzureWif;
pub use gcp::GcpWif;

use crate::signing::StaticCredential;
use async_trait::async_trait;
use iam_configuration::{
    AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig, WorkloadIdentityConfig,
};
use iam_domain::error::DomainError;
use iam_domain::port::{WorkloadCredential, WorkloadIdentity};
use security_invariants::wif::{
    resolve_workload_client, validate_aws_fields, validate_azure_fields, validate_gcp_fields,
    AwsParams, AzureParams, GcpParams, WifClient, WorkloadClient,
};
use std::sync::Arc;

pub(super) fn wif_error(err: &impl std::fmt::Display) -> DomainError {
    DomainError::external_service_error("workload_identity", &err.to_string())
}

struct IamCloudWif(WifClient);

#[async_trait]
impl WorkloadIdentity for IamCloudWif {
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        Ok(WorkloadCredential {
            secret: self.0.exchange().await.map_err(|err| wif_error(&err))?,
        })
    }
}

fn aws_params(config: &AwsWorkloadConfig) -> AwsParams<'_> {
    AwsParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        role_arn: &config.role_arn,
        role_session_name: &config.role_session_name,
        audience: &config.audience,
    }
}

fn gcp_params(config: &GcpWorkloadConfig) -> GcpParams<'_> {
    GcpParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        audience: &config.audience,
    }
}

fn azure_params(config: &AzureWorkloadConfig) -> AzureParams<'_> {
    AzureParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        tenant_id: &config.tenant_id,
        client_id: &config.client_id,
        scope: &config.scope,
    }
}

/// Validate AWS WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_aws_config(config: &AwsWorkloadConfig) -> Result<(), DomainError> {
    validate_aws_fields(aws_params(config)).map_err(|err| wif_error(&err))
}

/// Validate GCP WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_gcp_config(config: &GcpWorkloadConfig) -> Result<(), DomainError> {
    validate_gcp_fields(gcp_params(config)).map_err(|err| wif_error(&err))
}

/// Validate Azure WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_azure_config(config: &AzureWorkloadConfig) -> Result<(), DomainError> {
    validate_azure_fields(azure_params(config)).map_err(|err| wif_error(&err))
}

/// Compose a [`WorkloadIdentity`] from optional WIF config + static secret fallback.
///
/// # Errors
///
/// Returns [`DomainError`] on incomplete WIF config, unknown provider, or empty static secret.
pub fn compose_workload_identity(
    workload: Option<&WorkloadIdentityConfig>,
    static_secret: &str,
    credential_ref: &str,
) -> Result<Arc<dyn WorkloadIdentity>, DomainError> {
    let provider = workload.and_then(|w| w.provider.as_deref());
    let resolved = resolve_workload_client(
        provider,
        workload.and_then(|w| w.aws.as_ref()).map(aws_params),
        workload.and_then(|w| w.gcp.as_ref()).map(gcp_params),
        workload.and_then(|w| w.azure.as_ref()).map(azure_params),
    )
    .map_err(|err| wif_error(&err))?;
    match resolved {
        WorkloadClient::Static => Ok(Arc::new(StaticCredential::from_pair(
            credential_ref,
            static_secret,
        )?)),
        WorkloadClient::Cloud(client) => Ok(Arc::new(IamCloudWif(client))),
    }
}

#[cfg(test)]
mod compose_tests {
    use super::{
        compose_workload_identity, validate_aws_config, validate_azure_config, validate_gcp_config,
    };
    use iam_configuration::{
        AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig, WorkloadIdentityConfig,
    };

    #[tokio::test]
    async fn iam_compose_workload_wires_static_and_validates_providers() {
        let static_wi = compose_workload_identity(None, "s.static", "openbao-token").unwrap();
        assert_eq!(
            static_wi.resolve("openbao-token").await.unwrap().secret,
            "s.static"
        );
        assert!(validate_gcp_config(&GcpWorkloadConfig {
            token_url: "https://sts.googleapis.com/v1/token".into(),
            subject_token_file: "jwt".into(),
            audience: "aud".into(),
        })
        .is_ok());
        assert!(validate_azure_config(&AzureWorkloadConfig {
            token_url: "https://login.microsoftonline.com".into(),
            subject_token_file: "jwt".into(),
            tenant_id: "t".into(),
            client_id: "c".into(),
            scope: "s".into(),
        })
        .is_ok());
        assert!(validate_aws_config(&AwsWorkloadConfig {
            token_url: "https://sts.amazonaws.com/".into(),
            subject_token_file: "jwt".into(),
            role_arn: "arn:r".into(),
            role_session_name: "s".into(),
            audience: "aud".into(),
        })
        .is_ok());
        let missing = WorkloadIdentityConfig {
            provider: Some("gcp".into()),
            aws: None,
            gcp: None,
            azure: None,
        };
        assert!(compose_workload_identity(Some(&missing), "s", "r").is_err());
    }
}
