//! OIDC Workload Identity Federation adapters (ADR-0307).
//!
//! Delegates hardened transport, URL validation, and cloud token exchange to
//! `security_invariants::wif`, keeping only Hive domain trait wiring here.

mod aws;
mod azure;
mod gcp;

pub use aws::AwsWif;
pub use azure::AzureWif;
pub use gcp::GcpWif;

use crate::iam::StaticCredential;
use async_trait::async_trait;
use hive_configuration::{
    AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig, WorkloadIdentityConfig,
};
use hive_domain::port::service::{WorkloadCredential, WorkloadIdentity};
use rustycog::core::error::DomainError;
use security_invariants::wif::{
    resolve_workload_client, validate_aws_fields, validate_azure_fields, validate_gcp_fields,
    AwsParams, AzureParams, GcpParams, WifClient, WorkloadClient,
};
use std::sync::Arc;

pub(super) fn map_wif_err(err: &impl std::fmt::Display) -> DomainError {
    DomainError::external_service_error("workload_identity", &err.to_string())
}

struct HiveCloudWif(WifClient);

#[async_trait]
impl WorkloadIdentity for HiveCloudWif {
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        let secret = self.0.exchange().await.map_err(|err| map_wif_err(&err))?;
        Ok(WorkloadCredential { secret })
    }
}

/// Validate AWS WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_aws_config(config: &AwsWorkloadConfig) -> Result<(), DomainError> {
    validate_aws_fields(AwsParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        role_arn: &config.role_arn,
        role_session_name: &config.role_session_name,
        audience: &config.audience,
    })
    .map_err(|err| map_wif_err(&err))
}

/// Validate GCP WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_gcp_config(config: &GcpWorkloadConfig) -> Result<(), DomainError> {
    validate_gcp_fields(GcpParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        audience: &config.audience,
    })
    .map_err(|err| map_wif_err(&err))
}

/// Validate Azure WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_azure_config(config: &AzureWorkloadConfig) -> Result<(), DomainError> {
    validate_azure_fields(AzureParams {
        token_url: &config.token_url,
        subject_token_file: &config.subject_token_file,
        tenant_id: &config.tenant_id,
        client_id: &config.client_id,
        scope: &config.scope,
    })
    .map_err(|err| map_wif_err(&err))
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
    let aws = workload.and_then(|w| w.aws.as_ref()).map(|c| AwsParams {
        token_url: &c.token_url,
        subject_token_file: &c.subject_token_file,
        role_arn: &c.role_arn,
        role_session_name: &c.role_session_name,
        audience: &c.audience,
    });
    let gcp = workload.and_then(|w| w.gcp.as_ref()).map(|c| GcpParams {
        token_url: &c.token_url,
        subject_token_file: &c.subject_token_file,
        audience: &c.audience,
    });
    let azure = workload
        .and_then(|w| w.azure.as_ref())
        .map(|c| AzureParams {
            token_url: &c.token_url,
            subject_token_file: &c.subject_token_file,
            tenant_id: &c.tenant_id,
            client_id: &c.client_id,
            scope: &c.scope,
        });
    match resolve_workload_client(
        workload.and_then(|w| w.provider.as_deref()),
        aws,
        gcp,
        azure,
    )
    .map_err(|err| map_wif_err(&err))?
    {
        WorkloadClient::Static => {
            let static_cred = StaticCredential::from_pair(credential_ref, static_secret)?;
            Ok(Arc::new(static_cred))
        }
        WorkloadClient::Cloud(client) => Ok(Arc::new(HiveCloudWif(client))),
    }
}

#[cfg(test)]
mod compose_tests {
    use super::{
        compose_workload_identity, validate_aws_config, validate_azure_config, validate_gcp_config,
    };
    use hive_configuration::{
        AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig, WorkloadIdentityConfig,
    };

    #[tokio::test]
    async fn compose_workload_wires_static_and_rejects_incomplete_or_unknown() {
        let wi = compose_workload_identity(None, "s.static", "iam-internal-token").expect("static");
        assert_eq!(
            wi.resolve("iam-internal-token").await.unwrap().secret,
            "s.static"
        );
        let aws = AwsWorkloadConfig {
            token_url: "https://sts.amazonaws.com/".into(),
            subject_token_file: "jwt".into(),
            role_arn: "arn:r".into(),
            role_session_name: "s".into(),
            audience: "aud".into(),
        };
        let gcp = GcpWorkloadConfig {
            token_url: "https://sts.googleapis.com/v1/token".into(),
            subject_token_file: "jwt".into(),
            audience: "aud".into(),
        };
        let az = AzureWorkloadConfig {
            token_url: "https://login.microsoftonline.com".into(),
            subject_token_file: "jwt".into(),
            tenant_id: "t".into(),
            client_id: "c".into(),
            scope: "s".into(),
        };
        validate_aws_config(&aws).unwrap();
        validate_gcp_config(&gcp).unwrap();
        validate_azure_config(&az).unwrap();
        let cfg = WorkloadIdentityConfig {
            provider: Some("unknown".into()),
            aws: Some(aws),
            gcp: Some(gcp),
            azure: Some(az),
        };
        assert!(compose_workload_identity(Some(&cfg), "s", "r").is_err());
    }

    #[tokio::test]
    async fn hive_wif_adapters_delegate_exchanges_to_shared_client() {
        use super::{AwsWif, AzureWif, GcpWif};
        use hive_domain::port::service::WorkloadIdentity;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let jwt = dir.path().join("tok.jwt");
        std::fs::write(&jwt, "jwt.body.sig").unwrap();
        let jwt_str = jwt.to_string_lossy().into_owned();

        for (route, body) in [
            ("/aws", "<R><SessionToken>aws-ok</SessionToken></R>"),
            ("/t/oauth2/v2.0/token", r#"{"access_token":"az-ok"}"#),
            ("/gcp", r#"{"access_token":"gcp-ok"}"#),
        ] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }
        let aws = AwsWif::new(&AwsWorkloadConfig {
            token_url: format!("{}/aws", server.uri()),
            subject_token_file: jwt_str.clone(),
            role_arn: "arn:r".into(),
            role_session_name: "s".into(),
            audience: "aud".into(),
        })
        .unwrap();
        assert_eq!(aws.resolve("ref").await.unwrap().secret, "aws-ok");

        let az = AzureWif::new(&AzureWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt_str.clone(),
            tenant_id: "t".into(),
            client_id: "c".into(),
            scope: "s".into(),
        })
        .unwrap();
        assert_eq!(az.resolve("ref").await.unwrap().secret, "az-ok");

        let gcp_cfg = GcpWorkloadConfig {
            token_url: format!("{}/gcp", server.uri()),
            subject_token_file: jwt_str,
            audience: "aud".into(),
        };
        assert_eq!(
            GcpWif::new(&gcp_cfg)
                .unwrap()
                .resolve("ref")
                .await
                .unwrap()
                .secret,
            "gcp-ok"
        );
        let composed = compose_workload_identity(
            Some(&WorkloadIdentityConfig {
                provider: Some("gcp".into()),
                aws: None,
                gcp: Some(gcp_cfg),
                azure: None,
            }),
            "unused",
            "ref",
        )
        .unwrap();
        assert_eq!(composed.resolve("ref").await.unwrap().secret, "gcp-ok");
    }
}
