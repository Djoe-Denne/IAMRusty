//! HTTP s2s client for IAM organization-signer RPC (ADR-0306).

use async_trait::async_trait;
use hive_configuration::IamServiceConfig;
use hive_domain::port::service::{
    ConfigureOrganizationSignerRequest, IamOrganizationSignerClient, OrganizationSignerResponse,
    WorkloadIdentity,
};
use reqwest::Client;
use rustycog::core::error::DomainError;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;
use uuid::Uuid;

use super::StaticCredential;

const IAM_INTERNAL_CREDENTIAL_REF: &str = "iam-internal-token";

/// HTTP client using `iam_service` `base_url` + [`WorkloadIdentity`] for `x-iam-internal-token`.
#[derive(Clone)]
pub struct HttpIamOrganizationSignerClient {
    base_url: String,
    credential_ref: String,
    workload: Option<Arc<dyn WorkloadIdentity>>,
    client: Client,
}

impl HttpIamOrganizationSignerClient {
    /// # Errors
    ///
    /// Returns [`DomainError`] if `api_key` is empty after trim or the HTTP client cannot be built.
    pub fn new(
        base_url: impl AsRef<str>,
        api_key: impl Into<String>,
        timeout_seconds: u64,
    ) -> Result<Self, DomainError> {
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(DomainError::external_service_error(
                "iam_service",
                "iam_service.api_key must not be empty",
            ));
        }
        let workload = Arc::new(StaticCredential::from_pair(
            IAM_INTERNAL_CREDENTIAL_REF,
            api_key,
        )?) as Arc<dyn WorkloadIdentity>;
        Self::with_workload(
            base_url,
            IAM_INTERNAL_CREDENTIAL_REF,
            workload,
            timeout_seconds,
        )
    }

    /// Build an mTLS-only client using the service's TLS certificate and trust roots,
    /// omitting any static `x-iam-internal-token` header.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the origin is not HTTPS or TLS material cannot be loaded.
    pub fn from_mtls(
        base_url: impl AsRef<str>,
        cert_path: &str,
        key_path: &str,
        ca_path: &str,
        timeout_seconds: u64,
    ) -> Result<Self, DomainError> {
        let base_url = base_url.as_ref().trim_end_matches('/').to_string();
        if !base_url.starts_with("https://") {
            return Err(DomainError::external_service_error(
                "iam_service",
                "mTLS organization signer client requires an https:// base_url",
            ));
        }
        let mut pem = std::fs::read(cert_path)
            .map_err(|_| DomainError::external_service_error("iam_service", "missing TLS cert"))?;
        pem.push(b'\n');
        pem.extend(
            std::fs::read(key_path).map_err(|_| {
                DomainError::external_service_error("iam_service", "missing TLS key")
            })?,
        );
        let identity = reqwest::Identity::from_pem(&pem).map_err(|_| {
            DomainError::external_service_error("iam_service", "invalid TLS identity")
        })?;
        let ca = std::fs::read(ca_path)
            .map_err(|_| DomainError::external_service_error("iam_service", "missing TLS CA"))?;
        let roots = reqwest::Certificate::from_pem_bundle(&ca)
            .map_err(|_| DomainError::external_service_error("iam_service", "invalid TLS CA"))?;
        if roots.is_empty() {
            return Err(DomainError::external_service_error(
                "iam_service",
                "empty TLS CA bundle",
            ));
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .tls_built_in_root_certs(false)
            .identity(identity)
            .timeout(Duration::from_secs(timeout_seconds))
            .user_agent("Hive/iam-signer/1.0");
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        let client = builder
            .build()
            .map_err(|e| DomainError::external_service_error("iam_service", &e.to_string()))?;
        Ok(Self {
            base_url,
            credential_ref: String::new(),
            workload: None,
            client,
        })
    }

    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn with_workload(
        base_url: impl AsRef<str>,
        credential_ref: impl Into<String>,
        workload: Arc<dyn WorkloadIdentity>,
        timeout_seconds: u64,
    ) -> Result<Self, DomainError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(timeout_seconds))
            .user_agent("Hive/iam-signer/1.0")
            .build()
            .map_err(|e| DomainError::external_service_error("iam_service", &e.to_string()))?;
        Ok(Self {
            base_url: base_url.as_ref().trim_end_matches('/').to_string(),
            credential_ref: credential_ref.into(),
            workload: Some(workload),
            client,
        })
    }

    /// # Errors
    ///
    /// Returns [`DomainError`] if `api_key` is empty or the HTTP client cannot be built.
    pub fn from_config(config: &IamServiceConfig) -> Result<Self, DomainError> {
        Self::new(
            &config.base_url,
            config.api_key.clone(),
            config.timeout_seconds,
        )
    }

    async fn post_json<T, B>(&self, path: &str, body: Option<&B>) -> Result<T, DomainError>
    where
        T: DeserializeOwned + Send,
        B: Serialize + Send + Sync,
    {
        let url = format!("{}{path}", self.base_url);
        debug!(%url, "IAM organization signer RPC");
        let mut req = self
            .client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if let Some(workload) = &self.workload {
            let cred = workload.resolve(&self.credential_ref).await?;
            req = req.header("x-iam-internal-token", &cred.secret);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let response = req
            .send()
            .await
            .map_err(|e| DomainError::external_service_error("iam_service", &e.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::BAD_REQUEST {
            return Err(DomainError::external_service_error(
                "iam_service",
                "signing_invalid_input",
            ));
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(DomainError::external_service_error(
                "iam_service",
                "signing_admission_throttled",
            ));
        }
        if status == reqwest::StatusCode::CONFLICT {
            return Err(DomainError::external_service_error(
                "iam_service",
                "signing_epoch_conflict",
            ));
        }
        let text = response
            .text()
            .await
            .map_err(|e| DomainError::external_service_error("iam_service", &e.to_string()))?;
        if !status.is_success() {
            return Err(DomainError::external_service_error(
                "iam_service",
                &format!("HTTP {status}: {text}"),
            ));
        }
        serde_json::from_str(&text).map_err(|e| {
            DomainError::external_service_error("iam_service", &format!("invalid JSON: {e}"))
        })
    }
}

#[async_trait]
impl IamOrganizationSignerClient for HttpIamOrganizationSignerClient {
    async fn configure_organization_signer(
        &self,
        org_id: Uuid,
        request: &ConfigureOrganizationSignerRequest,
    ) -> Result<OrganizationSignerResponse, DomainError> {
        self.post_json(
            &format!("/iam/internal/organizations/{org_id}/signer/configure"),
            Some(request),
        )
        .await
    }

    async fn test_organization_signer(
        &self,
        org_id: Uuid,
    ) -> Result<OrganizationSignerResponse, DomainError> {
        self.post_json(
            &format!("/iam/internal/organizations/{org_id}/signer/test"),
            None::<&()>,
        )
        .await
    }

    async fn rotate_organization_signer(
        &self,
        org_id: Uuid,
    ) -> Result<OrganizationSignerResponse, DomainError> {
        self.post_json(
            &format!("/iam/internal/organizations/{org_id}/signer/rotate"),
            None::<&()>,
        )
        .await
    }

    async fn disable_organization_signer(
        &self,
        org_id: Uuid,
    ) -> Result<OrganizationSignerResponse, DomainError> {
        self.post_json(
            &format!("/iam/internal/organizations/{org_id}/signer/disable"),
            None::<&()>,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_config_rejects_empty_api_key() {
        let config = IamServiceConfig {
            base_url: "http://127.0.0.1:8080".into(),
            api_key: "  ".into(),
            timeout_seconds: 10,
            workload: None,
        };
        assert!(HttpIamOrganizationSignerClient::from_config(&config).is_err());
    }

    #[test]
    fn from_config_accepts_non_empty_api_key() {
        let config = IamServiceConfig {
            base_url: "http://127.0.0.1:8080".into(),
            api_key: "iam-internal-test-token".into(),
            timeout_seconds: 10,
            workload: None,
        };
        assert!(HttpIamOrganizationSignerClient::from_config(&config).is_ok());
    }

    #[tokio::test]
    async fn outbound400_is_opaque_invalid_input_while409_429_and_provider500_remain_distinct() {
        use wiremock::{
            matchers::{header, method, path},
            Mock, MockServer, ResponseTemplate,
        };
        for (status, marker) in [
            (400, "signing_invalid_input"),
            (409, "signing_epoch_conflict"),
            (429, "signing_admission_throttled"),
            (500, ""),
        ] {
            for version in [None, Some(0)] {
                let server = MockServer::start().await;
                let org = Uuid::new_v4();
                Mock::given(method("POST"))
                    .and(path(format!(
                        "/iam/internal/organizations/{org}/signer/configure"
                    )))
                    .and(header("x-iam-internal-token", "explicit-test-credential"))
                    .respond_with(
                        ResponseTemplate::new(status)
                            .set_body_string("must-not-expose-invalid-material-details"),
                    )
                    .expect(1)
                    .mount(&server)
                    .await;
                let client = HttpIamOrganizationSignerClient::new(
                    server.uri(),
                    "explicit-test-credential",
                    5,
                )
                .unwrap();
                let err = client
                    .configure_organization_signer(
                        org,
                        &ConfigureOrganizationSignerRequest {
                            provider_type: "openbao_transit".into(),
                            provider_key_ref: format!("org-{org}-key"),
                            provider_key_version: version,
                            credential_ref: Some(format!("org-{org}-credential")),
                            public_key: "public-material".into(),
                            org_slug: "db-org".into(),
                        },
                    )
                    .await
                    .unwrap_err();
                if status == 500 {
                    assert!(
                        matches!(err,DomainError::ExternalServiceError {ref message,..} if message!="signing_invalid_input")
                    );
                } else {
                    assert!(
                        matches!(err,DomainError::ExternalServiceError {ref service,ref message} if service=="iam_service" && message==marker)
                    );
                }
                let requests = server.received_requests().await.unwrap();
                assert_eq!(requests.len(), 1);
                let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
                assert_eq!(
                    body.get("provider_key_version")
                        .and_then(serde_json::Value::as_u64),
                    version.map(u64::from)
                );
                assert_eq!(body["org_slug"], "db-org");
            }
        }
    }

    #[test]
    fn from_mtls_validates_https_and_loads_pem_identity() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cert_path = dir.path().join("client.crt");
        let key_path = dir.path().join("client.key");
        let ca_path = dir.path().join("ca.crt");
        let cert_s = cert_path.to_str().expect("utf8");
        let key_s = key_path.to_str().expect("utf8");
        let ca_s = ca_path.to_str().expect("utf8");
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "http://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        let generated =
            rcgen::generate_simple_self_signed(vec!["hive-service".to_owned()]).expect("cert");
        std::fs::write(&cert_path, generated.cert.pem()).expect("write cert");
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        std::fs::write(&key_path, "not-a-key").expect("write bad key");
        std::fs::write(&ca_path, "").expect("write empty ca");
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        std::fs::write(&key_path, generated.key_pair.serialize_pem()).expect("write key");
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        std::fs::write(&ca_path, "not-a-ca").expect("write bad ca");
        assert!(HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .is_err());
        std::fs::write(&ca_path, generated.cert.pem()).expect("write ca");
        let client = HttpIamOrganizationSignerClient::from_mtls(
            "https://iam.example.test/",
            cert_s,
            key_s,
            ca_s,
            5,
        )
        .expect("valid mtls client");
        assert!(client.workload.is_none());
        assert_eq!(client.base_url, "https://iam.example.test");
    }
}
