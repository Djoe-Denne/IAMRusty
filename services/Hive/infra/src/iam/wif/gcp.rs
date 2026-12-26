//! GCP STS token-exchange WIF adapter (ADR-0307).

use super::{build_wif_http_client, read_bounded_wif_body, read_subject_token};
use async_trait::async_trait;
use hive_configuration::GcpWorkloadConfig;
use hive_domain::port::service::{WorkloadCredential, WorkloadIdentity};
use reqwest::Client;
use rustycog::core::error::DomainError;
use serde::Deserialize;
use tracing::debug;

/// Exchanges a file-backed OIDC JWT for a GCP `access_token`.
pub struct GcpWif {
    client: Client,
    token_url: String,
    subject_token_file: String,
    audience: String,
}

#[derive(Debug, Deserialize)]
struct GcpTokenResponse {
    access_token: String,
}

impl GcpWif {
    /// Build a GCP WIF adapter from validated config.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn new(config: &GcpWorkloadConfig) -> Result<Self, DomainError> {
        let client = build_wif_http_client(&config.token_url)?;
        Ok(Self {
            client,
            token_url: config.token_url.clone(),
            subject_token_file: config.subject_token_file.clone(),
            audience: config.audience.clone(),
        })
    }
}

#[async_trait]
impl WorkloadIdentity for GcpWif {
    /// # Errors
    ///
    /// Returns [`DomainError`] when the subject token cannot be read or STS exchange fails.
    async fn resolve(&self, _credential_ref: &str) -> Result<WorkloadCredential, DomainError> {
        let subject_token = read_subject_token(&self.subject_token_file)?;
        let form = [
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("audience", self.audience.as_str()),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("subject_token", subject_token.as_str()),
            ("subject_token_type", "urn:ietf:params:oauth:token-type:jwt"),
            ("scope", "https://www.googleapis.com/auth/cloud-platform"),
        ];
        debug!("GCP WIF token exchange");
        let response = self
            .client
            .post(&self.token_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .form(&form)
            .send()
            .await
            .map_err(|_| {
                DomainError::external_service_error("workload_identity", "GCP token request failed")
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(DomainError::external_service_error(
                "workload_identity",
                &format!("GCP STS HTTP {status}"),
            ));
        }
        let body = read_bounded_wif_body(response, "GCP").await?;
        let parsed: GcpTokenResponse = serde_json::from_str(&body).map_err(|_| {
            DomainError::external_service_error("workload_identity", "GCP STS invalid JSON")
        })?;
        if parsed.access_token.trim().is_empty() {
            return Err(DomainError::external_service_error(
                "workload_identity",
                "GCP STS response missing access_token",
            ));
        }
        Ok(WorkloadCredential {
            secret: parsed.access_token,
        })
    }
}
