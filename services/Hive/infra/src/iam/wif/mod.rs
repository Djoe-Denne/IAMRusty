//! OIDC Workload Identity Federation adapters (ADR-0307).
//!
//! AWS / GCP / Azure exchange a file-backed JWT for a short-lived secret.
//! Static fallback only when `provider` is absent or `static`.

mod aws;
mod azure;
mod gcp;

pub use aws::AwsWif;
pub use azure::AzureWif;
pub use gcp::GcpWif;

use crate::iam::StaticCredential;
use hive_configuration::{
    AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig, WorkloadIdentityConfig,
};
use hive_domain::port::service::WorkloadIdentity;
use rustycog::core::error::DomainError;
use std::sync::Arc;

fn require_non_empty(field: &str, value: &str) -> Result<(), DomainError> {
    if value.trim().is_empty() {
        return Err(DomainError::external_service_error(
            "workload_identity",
            &format!("wif config incomplete: {field} must not be empty"),
        ));
    }
    Ok(())
}

fn incomplete(provider: &str) -> DomainError {
    DomainError::external_service_error(
        "workload_identity",
        &format!("wif config incomplete: provider={provider} missing nested block"),
    )
}

const MAX_WIF_RESPONSE_BYTES: usize = 64 * 1024;

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

fn validate_wif_token_url_for_env(
    field: &str,
    raw: &str,
    explicit_hardened: bool,
) -> Result<bool, DomainError> {
    require_non_empty(field, raw)?;
    let parsed = reqwest::Url::parse(raw.trim()).map_err(|_| {
        DomainError::external_service_error(
            "workload_identity",
            &format!("wif config invalid URL: {field}"),
        )
    })?;
    if !parsed.has_host() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DomainError::external_service_error(
            "workload_identity",
            &format!("wif config invalid host/credentials: {field}"),
        ));
    }
    match parsed.scheme() {
        "https" => Ok(true),
        "http" if is_loopback_host(parsed.host_str()) => {
            if explicit_hardened {
                return Err(DomainError::external_service_error(
                    "workload_identity",
                    &format!("wif config requires https:// in hardened runtime: {field}"),
                ));
            }
            Ok(false)
        }
        _ => Err(DomainError::external_service_error(
            "workload_identity",
            &format!("wif config requires https:// for non-loopback endpoint: {field}"),
        )),
    }
}

fn validate_wif_token_url(field: &str, raw: &str) -> Result<bool, DomainError> {
    let hardened = security_invariants::is_hardened_process_env();
    validate_wif_token_url_for_env(field, raw, hardened)
}

/// Build the hardened HTTP client shared by AWS, Azure, and GCP WIF token exchangers:
/// no ambient proxy, no HTTP redirects, TLS 1.2+ minimum, optional HTTPS-only enforcement,
/// and bounded timeouts.
pub(super) fn build_wif_http_client(token_url: &str) -> Result<reqwest::Client, DomainError> {
    let https_only = validate_wif_token_url("token_url", token_url)?;
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .https_only(https_only)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|_| {
            DomainError::external_service_error(
                "workload_identity",
                "HTTP client initialization failed",
            )
        })
}

/// Read an STS/OIDC token exchange response body with a strict 64 KiB cap so a
/// compromised or misconfigured endpoint cannot exhaust service memory.
pub(super) async fn read_bounded_wif_body(
    mut response: reqwest::Response,
    label: &str,
) -> Result<String, DomainError> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_WIF_RESPONSE_BYTES as u64)
    {
        return Err(DomainError::external_service_error(
            "workload_identity",
            &format!("{label} response exceeds maximum size"),
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| {
        DomainError::external_service_error(
            "workload_identity",
            &format!("{label} token response failed"),
        )
    })? {
        if bytes.len().saturating_add(chunk.len()) > MAX_WIF_RESPONSE_BYTES {
            return Err(DomainError::external_service_error(
                "workload_identity",
                &format!("{label} response exceeds maximum size"),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| {
        DomainError::external_service_error(
            "workload_identity",
            &format!("{label} token response invalid UTF-8"),
        )
    })
}

/// Validate AWS WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_aws_config(config: &AwsWorkloadConfig) -> Result<(), DomainError> {
    let _ = validate_wif_token_url("aws.token_url", &config.token_url)?;
    require_non_empty("aws.subject_token_file", &config.subject_token_file)?;
    require_non_empty("aws.role_arn", &config.role_arn)?;
    require_non_empty("aws.role_session_name", &config.role_session_name)?;
    require_non_empty("aws.audience", &config.audience)?;
    Ok(())
}

/// Validate GCP WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_gcp_config(config: &GcpWorkloadConfig) -> Result<(), DomainError> {
    let _ = validate_wif_token_url("gcp.token_url", &config.token_url)?;
    require_non_empty("gcp.subject_token_file", &config.subject_token_file)?;
    require_non_empty("gcp.audience", &config.audience)?;
    Ok(())
}

/// Validate Azure WIF required fields (fail-closed at composition).
///
/// # Errors
///
/// Returns [`DomainError`] when any required field is empty or uses a disallowed scheme.
pub fn validate_azure_config(config: &AzureWorkloadConfig) -> Result<(), DomainError> {
    let _ = validate_wif_token_url("azure.token_url", &config.token_url)?;
    require_non_empty("azure.subject_token_file", &config.subject_token_file)?;
    require_non_empty("azure.tenant_id", &config.tenant_id)?;
    require_non_empty("azure.client_id", &config.client_id)?;
    require_non_empty("azure.scope", &config.scope)?;
    Ok(())
}

/// Compose a [`WorkloadIdentity`] from optional WIF config + static secret fallback.
///
/// - `provider` absent / `static` → [`StaticCredential`] (empty static secret = existing fail-closed)
/// - `aws` | `gcp` | `azure` with missing nested fields → [`Err`] (no silent static fallback)
///
/// # Errors
///
/// Returns [`DomainError`] on incomplete WIF config, unknown provider, or empty static secret.
pub fn compose_workload_identity(
    workload: Option<&WorkloadIdentityConfig>,
    static_secret: &str,
    credential_ref: &str,
) -> Result<Arc<dyn WorkloadIdentity>, DomainError> {
    let provider = workload
        .and_then(|w| w.provider.as_deref())
        .unwrap_or("static")
        .trim()
        .to_ascii_lowercase();

    match provider.as_str() {
        "" | "static" => {
            let static_cred = StaticCredential::from_pair(credential_ref, static_secret)?;
            Ok(Arc::new(static_cred) as Arc<dyn WorkloadIdentity>)
        }
        "aws" => {
            let cfg = workload
                .and_then(|w| w.aws.as_ref())
                .ok_or_else(|| incomplete("aws"))?;
            validate_aws_config(cfg)?;
            Ok(Arc::new(AwsWif::new(cfg)?) as Arc<dyn WorkloadIdentity>)
        }
        "gcp" => {
            let cfg = workload
                .and_then(|w| w.gcp.as_ref())
                .ok_or_else(|| incomplete("gcp"))?;
            validate_gcp_config(cfg)?;
            Ok(Arc::new(GcpWif::new(cfg)?) as Arc<dyn WorkloadIdentity>)
        }
        "azure" => {
            let cfg = workload
                .and_then(|w| w.azure.as_ref())
                .ok_or_else(|| incomplete("azure"))?;
            validate_azure_config(cfg)?;
            Ok(Arc::new(AzureWif::new(cfg)?) as Arc<dyn WorkloadIdentity>)
        }
        other => Err(DomainError::external_service_error(
            "workload_identity",
            &format!("unknown workload provider: {other}"),
        )),
    }
}

pub(crate) fn read_subject_token(path: &str) -> Result<String, DomainError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        DomainError::external_service_error(
            "workload_identity",
            &format!("failed to read subject_token_file: {e}"),
        )
    })?;
    let token = raw.trim();
    if token.is_empty() {
        return Err(DomainError::external_service_error(
            "workload_identity",
            "subject_token_file is empty",
        ));
    }
    Ok(token.to_string())
}

pub(crate) fn extract_xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let value = body[start..end].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod compose_tests {
    use super::*;
    use hive_configuration::AwsWorkloadConfig;

    #[test]
    fn compose_workload_static_when_unset() {
        let wi = compose_workload_identity(None, "s.static", "iam-internal-token").expect("static");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let cred = rt
            .block_on(wi.resolve("iam-internal-token"))
            .expect("resolve static");
        assert_eq!(cred.secret, "s.static");
    }

    #[test]
    fn compose_workload_aws_incomplete_is_fail_closed() {
        let cfg = WorkloadIdentityConfig {
            provider: Some("aws".into()),
            aws: Some(AwsWorkloadConfig {
                token_url: "http://127.0.0.1:3000".into(),
                subject_token_file: "config/test-oidc.jwt".into(),
                role_arn: String::new(),
                role_session_name: "sess".into(),
                audience: "aud".into(),
            }),
            gcp: None,
            azure: None,
        };
        let result = compose_workload_identity(Some(&cfg), "s.static", "iam-internal-token");
        assert!(result.is_err(), "incomplete aws must fail-closed");
        let msg = result.err().expect("err").to_string();
        assert!(
            msg.contains("incomplete") || msg.contains("role_arn"),
            "unexpected err: {msg}"
        );
    }

    #[test]
    fn compose_workload_gcp_missing_block_is_fail_closed() {
        let cfg = WorkloadIdentityConfig {
            provider: Some("gcp".into()),
            aws: None,
            gcp: None,
            azure: None,
        };
        let result = compose_workload_identity(Some(&cfg), "s.static", "iam-internal-token");
        assert!(result.is_err(), "missing gcp block must fail-closed");
        let msg = result.err().expect("err").to_string();
        assert!(
            msg.contains("incomplete") || msg.contains("gcp"),
            "unexpected err: {msg}"
        );
    }

    #[test]
    fn compose_workload_unknown_provider_is_err() {
        let cfg = WorkloadIdentityConfig {
            provider: Some("not-a-cloud".into()),
            aws: None,
            gcp: None,
            azure: None,
        };
        let result = compose_workload_identity(Some(&cfg), "s.static", "iam-internal-token");
        assert!(result.is_err(), "unknown provider must be err");
        let msg = result.err().expect("err").to_string();
        assert!(msg.contains("unknown"), "unexpected err: {msg}");
    }

    #[test]
    fn wif_rejects_non_loopback_http_and_embedded_credentials() {
        for bad_url in [
            "http://sts.amazonaws.com/",
            "http://10.0.0.10:8080/token",
            "https://user:pass@sts.amazonaws.com/",
            "ftp://sts.amazonaws.com/",
        ] {
            assert!(
                validate_wif_token_url("aws.token_url", bad_url).is_err(),
                "expected rejection for {bad_url}"
            );
        }
        assert!(validate_wif_token_url("aws.token_url", "https://sts.amazonaws.com/").unwrap());
        assert!(
            validate_wif_token_url_for_env("aws.token_url", "http://127.0.0.1:8080/", true)
                .is_err()
        );
        assert!(
            !validate_wif_token_url_for_env("aws.token_url", "http://127.0.0.1:8080/", false)
                .unwrap()
        );
        assert!(validate_wif_token_url_for_env("aws.token_url", "not a url", false).is_err());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wif_adapters_exchange_tokens_over_loopback() {
        use hive_configuration::{AzureWorkloadConfig, GcpWorkloadConfig};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let jwt_path = dir.path().join("subject.jwt");
        std::fs::write(&jwt_path, "eyJhbGciOiJSUzI1NiJ9.payload.sig\n").unwrap();
        let jwt_str = jwt_path.to_str().unwrap().to_owned();

        Mock::given(method("POST"))
            .and(path("/aws"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "<AssumeRoleWithWebIdentityResponse><Credentials><SessionToken>aws-tok</SessionToken></Credentials></AssumeRoleWithWebIdentityResponse>",
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/tenant-1/oauth2/v2.0/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(r#"{"access_token":"az-tok"}"#),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/gcp"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(r#"{"access_token":"gcp-tok"}"#),
            )
            .mount(&server)
            .await;

        let aws = AwsWif::new(&AwsWorkloadConfig {
            token_url: format!("{}/aws", server.uri()),
            subject_token_file: jwt_str.clone(),
            role_arn: "arn:aws:iam::123:role/r".into(),
            role_session_name: "s".into(),
            audience: "sts".into(),
        })
        .unwrap();
        assert_eq!(aws.resolve("ref").await.unwrap().secret, "aws-tok");

        let azure = AzureWif::new(&AzureWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt_str.clone(),
            tenant_id: "tenant-1".into(),
            client_id: "cid".into(),
            scope: "api://s/.default".into(),
        })
        .unwrap();
        assert_eq!(azure.resolve("ref").await.unwrap().secret, "az-tok");

        let gcp = GcpWif::new(&GcpWorkloadConfig {
            token_url: format!("{}/gcp", server.uri()),
            subject_token_file: jwt_str,
            audience: "aud".into(),
        })
        .unwrap();
        assert_eq!(gcp.resolve("ref").await.unwrap().secret, "gcp-tok");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wif_adapters_reject_oversized_invalid_utf8_and_http_errors() {
        use hive_configuration::{AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let jwt_path = dir.path().join("subject.jwt");
        std::fs::write(&jwt_path, "eyJhbGciOiJSUzI1NiJ9.payload.sig\n").unwrap();
        let jwt_str = jwt_path.to_str().unwrap().to_owned();

        Mock::given(method("POST"))
            .and(path("/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 70 * 1024]))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/bad-utf8"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0xff_u8; 16]))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/bad-json"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not-json"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/bad-tenant/oauth2/v2.0/token"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not-json"))
            .mount(&server)
            .await;

        let oversized = GcpWif::new(&GcpWorkloadConfig {
            token_url: format!("{}/oversized", server.uri()),
            subject_token_file: jwt_str.clone(),
            audience: "aud".into(),
        })
        .unwrap();
        assert!(oversized.resolve("ref").await.is_err());

        let bad_utf8 = GcpWif::new(&GcpWorkloadConfig {
            token_url: format!("{}/bad-utf8", server.uri()),
            subject_token_file: jwt_str.clone(),
            audience: "aud".into(),
        })
        .unwrap();
        assert!(bad_utf8.resolve("ref").await.is_err());

        let bad_gcp = GcpWif::new(&GcpWorkloadConfig {
            token_url: format!("{}/bad-json", server.uri()),
            subject_token_file: jwt_str.clone(),
            audience: "aud".into(),
        })
        .unwrap();
        assert!(bad_gcp.resolve("ref").await.is_err());

        let bad_az = AzureWif::new(&AzureWorkloadConfig {
            token_url: server.uri(),
            subject_token_file: jwt_str,
            tenant_id: "bad-tenant".into(),
            client_id: "cid".into(),
            scope: "api://s/.default".into(),
        })
        .unwrap();
        assert!(bad_az.resolve("ref").await.is_err());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn wif_adapters_map_transport_failures_cleanly() {
        use hive_configuration::{AwsWorkloadConfig, AzureWorkloadConfig, GcpWorkloadConfig};

        let dir = tempfile::tempdir().unwrap();
        let jwt_path = dir.path().join("subject.jwt");
        std::fs::write(&jwt_path, "eyJhbGciOiJSUzI1NiJ9.payload.sig\n").unwrap();
        let jwt_str = jwt_path.to_str().unwrap().to_owned();

        let dead_aws = AwsWif::new(&AwsWorkloadConfig {
            token_url: "http://127.0.0.1:1/aws".into(),
            subject_token_file: jwt_str.clone(),
            role_arn: "arn:aws:iam::123:role/r".into(),
            role_session_name: "s".into(),
            audience: "sts".into(),
        })
        .unwrap();
        assert!(dead_aws.resolve("ref").await.is_err());

        let dead_az = AzureWif::new(&AzureWorkloadConfig {
            token_url: "http://127.0.0.1:1".into(),
            subject_token_file: jwt_str.clone(),
            tenant_id: "t".into(),
            client_id: "cid".into(),
            scope: "s".into(),
        })
        .unwrap();
        assert!(dead_az.resolve("ref").await.is_err());

        let dead_gcp = GcpWif::new(&GcpWorkloadConfig {
            token_url: "http://127.0.0.1:1/gcp".into(),
            subject_token_file: jwt_str,
            audience: "aud".into(),
        })
        .unwrap();
        assert!(dead_gcp.resolve("ref").await.is_err());
    }
}
