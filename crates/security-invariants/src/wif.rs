//! Shared hardened OIDC Workload Identity Federation (WIF) token exchange
//! transport and validation helpers (ADR-0307).
//!
//! Centralizes HTTPS scheme validation, proxy-less / redirect-less TLS 1.2+
//! client construction, 64 KiB bounded response reads, and AWS/Azure/GCP token
//! exchanges so every service enforces identical fail-closed controls.

use anyhow::{bail, Context};
use reqwest::Client;
use serde::Deserialize;
use std::time::Duration;

/// Strict upper bound (64 KiB) for STS/OIDC token exchange responses.
pub const MAX_WIF_RESPONSE_BYTES: usize = 64 * 1024;

/// Supported workload identity providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifProvider {
    /// Static configured credential fallback.
    Static,
    /// AWS STS `AssumeRoleWithWebIdentity`.
    Aws,
    /// Google Cloud STS token exchange.
    Gcp,
    /// Azure AD client-assertion token exchange.
    Azure,
}

impl WifProvider {
    /// Parse an optional configured provider string (absent or `"static"` maps to [`Self::Static`]).
    ///
    /// # Errors
    ///
    /// Returns an error when an unrecognized provider name is supplied.
    pub fn parse(raw: Option<&str>) -> anyhow::Result<Self> {
        let normalized = raw.unwrap_or("static").trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "static" => Ok(Self::Static),
            "aws" => Ok(Self::Aws),
            "gcp" => Ok(Self::Gcp),
            "azure" => Ok(Self::Azure),
            other => bail!("unknown workload provider: {other}"),
        }
    }
}

/// Borrowed AWS WIF parameters for service-agnostic validation and construction.
#[derive(Debug, Clone, Copy)]
pub struct AwsParams<'a> {
    /// AWS STS endpoint URL.
    pub token_url: &'a str,
    /// Path to the projected OIDC JWT file.
    pub subject_token_file: &'a str,
    /// IAM role ARN to assume.
    pub role_arn: &'a str,
    /// STS session name.
    pub role_session_name: &'a str,
    /// Expected OIDC audience.
    pub audience: &'a str,
}

/// Borrowed GCP WIF parameters for service-agnostic validation and construction.
#[derive(Debug, Clone, Copy)]
pub struct GcpParams<'a> {
    /// GCP STS token exchange URL.
    pub token_url: &'a str,
    /// Path to the projected OIDC JWT file.
    pub subject_token_file: &'a str,
    /// Workload identity pool provider audience.
    pub audience: &'a str,
}

/// Borrowed Azure WIF parameters for service-agnostic validation and construction.
#[derive(Debug, Clone, Copy)]
pub struct AzureParams<'a> {
    /// Azure AD authority base URL.
    pub token_url: &'a str,
    /// Path to the projected client-assertion JWT file.
    pub subject_token_file: &'a str,
    /// Azure AD tenant identifier.
    pub tenant_id: &'a str,
    /// Managed/federated application client identifier.
    pub client_id: &'a str,
    /// Requested `OAuth2` scope.
    pub scope: &'a str,
}

/// Validated cloud WIF exchanger across supported cloud providers.
#[derive(Debug)]
pub enum WifClient {
    /// AWS STS `AssumeRoleWithWebIdentity`.
    Aws(AwsWifClient),
    /// Google Cloud STS token exchange.
    Gcp(GcpWifClient),
    /// Azure AD client-assertion token exchange.
    Azure(AzureWifClient),
}

impl WifClient {
    /// Exchange the configured file-backed JWT for a short-lived cloud secret.
    ///
    /// # Errors
    ///
    /// Returns an error when the projected token cannot be read or the cloud exchange fails.
    pub async fn exchange(&self) -> anyhow::Result<String> {
        match self {
            Self::Aws(client) => client.exchange().await,
            Self::Gcp(client) => client.exchange().await,
            Self::Azure(client) => client.exchange().await,
        }
    }
}

/// Result of resolving a service's workload identity configuration.
#[derive(Debug)]
pub enum WorkloadClient {
    /// Use the service's static credential provider.
    Static,
    /// Use a validated cloud WIF exchanger.
    Cloud(WifClient),
}

/// Ensure a required WIF configuration field is non-empty after trimming.
///
/// # Errors
///
/// Returns an error when `value` is empty or whitespace-only.
pub fn require_non_empty(field: &str, value: &str) -> anyhow::Result<()> {
    if value.trim().is_empty() {
        bail!("wif config incomplete: {field} must not be empty");
    }
    Ok(())
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

/// Validate a WIF token exchange endpoint URL under an explicit hardened flag.
///
/// Returns `Ok(true)` when HTTPS-only must be enforced on the HTTP client and
/// `Ok(false)` only for loopback `http://` fixtures in local development/test.
///
/// # Errors
///
/// Returns an error when the URL is blank, malformed, contains embedded
/// credentials, uses an unsupported scheme, or uses `http://` outside local
/// loopback development/test runtimes.
pub fn validate_token_url_for_env(
    field: &str,
    raw: &str,
    explicit_hardened: bool,
) -> anyhow::Result<bool> {
    require_non_empty(field, raw)?;
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|_| anyhow::anyhow!("wif config invalid URL: {field}"))?;
    if !parsed.has_host() || !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("wif config invalid host/credentials: {field}");
    }
    match parsed.scheme() {
        "https" => Ok(true),
        "http" if is_loopback_host(parsed.host_str()) => {
            if explicit_hardened {
                bail!("wif config requires https:// in hardened runtime: {field}");
            }
            Ok(false)
        }
        _ => bail!("wif config requires https:// for non-loopback endpoint: {field}"),
    }
}

/// Validate a WIF token exchange endpoint URL against the current process `RUN_ENV`.
///
/// # Errors
///
/// Returns an error when [`validate_token_url_for_env`] rejects the URL.
pub fn validate_token_url(field: &str, raw: &str) -> anyhow::Result<bool> {
    validate_token_url_for_env(field, raw, crate::is_hardened_process_env())
}

/// Validate AWS WIF configuration fields (fail-closed at composition).
///
/// # Errors
///
/// Returns an error when any required field is empty or `token_url` fails validation.
pub fn validate_aws_fields(params: AwsParams<'_>) -> anyhow::Result<()> {
    let _ = validate_token_url("aws.token_url", params.token_url)?;
    require_non_empty("aws.subject_token_file", params.subject_token_file)?;
    require_non_empty("aws.role_arn", params.role_arn)?;
    require_non_empty("aws.role_session_name", params.role_session_name)?;
    require_non_empty("aws.audience", params.audience)?;
    Ok(())
}

/// Validate GCP WIF configuration fields (fail-closed at composition).
///
/// # Errors
///
/// Returns an error when any required field is empty or `token_url` fails validation.
pub fn validate_gcp_fields(params: GcpParams<'_>) -> anyhow::Result<()> {
    let _ = validate_token_url("gcp.token_url", params.token_url)?;
    require_non_empty("gcp.subject_token_file", params.subject_token_file)?;
    require_non_empty("gcp.audience", params.audience)?;
    Ok(())
}

/// Validate Azure WIF configuration fields (fail-closed at composition).
///
/// # Errors
///
/// Returns an error when any required field is empty or `token_url` fails validation.
pub fn validate_azure_fields(params: AzureParams<'_>) -> anyhow::Result<()> {
    let _ = validate_token_url("azure.token_url", params.token_url)?;
    require_non_empty("azure.subject_token_file", params.subject_token_file)?;
    require_non_empty("azure.tenant_id", params.tenant_id)?;
    require_non_empty("azure.client_id", params.client_id)?;
    require_non_empty("azure.scope", params.scope)?;
    Ok(())
}

fn build_http_client_for_env(token_url: &str, explicit_hardened: bool) -> anyhow::Result<Client> {
    let https_only = validate_token_url_for_env("token_url", token_url, explicit_hardened)?;
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .https_only(https_only)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| anyhow::anyhow!("HTTP client initialization failed"))
}

/// Build the hardened HTTP client shared by AWS, Azure, and GCP WIF token exchangers:
/// no ambient proxy, no HTTP redirects, TLS 1.2+ minimum, HTTPS-only enforcement,
/// and bounded connect/request timeouts.
///
/// # Errors
///
/// Returns an error if `token_url` fails validation or the client cannot be built.
pub fn build_http_client(token_url: &str) -> anyhow::Result<Client> {
    build_http_client_for_env(token_url, crate::is_hardened_process_env())
}

/// Validate and resolve a service's optional WIF configuration into either
/// [`WorkloadClient::Static`] or a fail-closed [`WorkloadClient::Cloud`] client.
///
/// # Errors
///
/// Returns an error on unknown provider, missing nested config block, empty
/// required fields, or disallowed token URL scheme.
pub fn resolve_workload_client(
    provider: Option<&str>,
    aws: Option<AwsParams<'_>>,
    gcp: Option<GcpParams<'_>>,
    azure: Option<AzureParams<'_>>,
) -> anyhow::Result<WorkloadClient> {
    match WifProvider::parse(provider)? {
        WifProvider::Static => Ok(WorkloadClient::Static),
        WifProvider::Aws => {
            let cfg = aws.ok_or_else(|| {
                anyhow::anyhow!("wif config incomplete: provider=aws missing nested block")
            })?;
            validate_aws_fields(cfg)?;
            Ok(WorkloadClient::Cloud(WifClient::Aws(AwsWifClient::new(
                cfg,
            )?)))
        }
        WifProvider::Gcp => {
            let cfg = gcp.ok_or_else(|| {
                anyhow::anyhow!("wif config incomplete: provider=gcp missing nested block")
            })?;
            validate_gcp_fields(cfg)?;
            Ok(WorkloadClient::Cloud(WifClient::Gcp(GcpWifClient::new(
                cfg,
            )?)))
        }
        WifProvider::Azure => {
            let cfg = azure.ok_or_else(|| {
                anyhow::anyhow!("wif config incomplete: provider=azure missing nested block")
            })?;
            validate_azure_fields(cfg)?;
            Ok(WorkloadClient::Cloud(WifClient::Azure(
                AzureWifClient::new(cfg)?,
            )))
        }
    }
}

/// Read an STS/OIDC token exchange response body with a strict [`MAX_WIF_RESPONSE_BYTES`] cap.
///
/// # Errors
///
/// Returns an error when the body exceeds 64 KiB, fails during streaming, or is not valid UTF-8.
pub async fn read_bounded_body(
    mut response: reqwest::Response,
    label: &str,
) -> anyhow::Result<String> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_WIF_RESPONSE_BYTES as u64)
    {
        bail!("{label} response exceeds maximum size");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("{label} token response failed"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_WIF_RESPONSE_BYTES {
            bail!("{label} response exceeds maximum size");
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{label} token response invalid UTF-8"))
}

/// Read and trim a file-backed projected OIDC JWT subject token.
///
/// # Errors
///
/// Returns an error when the file cannot be read or is empty after trimming.
pub fn read_subject_token(path: &str) -> anyhow::Result<String> {
    let raw = std::fs::read_to_string(path).context("failed to read subject_token_file")?;
    let token = raw.trim();
    if token.is_empty() {
        bail!("subject_token_file is empty");
    }
    Ok(token.to_owned())
}

/// Extract a non-empty text value wrapped in `<tag>...</tag>`.
#[must_use]
pub fn extract_xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let value = body[start..end].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

#[derive(Debug, Deserialize)]
struct AccessTokenResponse {
    access_token: String,
}

async fn post_form_bounded(
    client: &Client,
    url: &str,
    form: &[(&str, &str)],
    provider: &str,
    http_label: &str,
) -> anyhow::Result<String> {
    let response = client
        .post(url)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .form(form)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("{provider} token request failed"))?;
    let status = response.status();
    let body = read_bounded_body(response, provider).await?;
    if !status.is_success() {
        bail!("{http_label} HTTP {status}");
    }
    Ok(body)
}

fn parse_access_token(body: &str, provider: &str) -> anyhow::Result<String> {
    let parsed: AccessTokenResponse =
        serde_json::from_str(body).map_err(|_| anyhow::anyhow!("{provider} token invalid JSON"))?;
    if parsed.access_token.trim().is_empty() {
        bail!("{provider} token response missing access_token");
    }
    Ok(parsed.access_token)
}

/// Hardened AWS STS `AssumeRoleWithWebIdentity` client.
#[derive(Debug)]
pub struct AwsWifClient {
    client: Client,
    token_url: String,
    subject_token_file: String,
    role_arn: String,
    role_session_name: String,
    audience: String,
}

impl AwsWifClient {
    /// Construct a hardened AWS WIF client using the process `RUN_ENV`.
    ///
    /// # Errors
    ///
    /// Returns an error if `token_url` fails validation or the HTTP client cannot be built.
    pub fn new(params: AwsParams<'_>) -> anyhow::Result<Self> {
        Self::new_for_env(params, crate::is_hardened_process_env())
    }

    fn new_for_env(params: AwsParams<'_>, explicit_hardened: bool) -> anyhow::Result<Self> {
        let client = build_http_client_for_env(params.token_url, explicit_hardened)?;
        Ok(Self {
            client,
            token_url: params.token_url.to_owned(),
            subject_token_file: params.subject_token_file.to_owned(),
            role_arn: params.role_arn.to_owned(),
            role_session_name: params.role_session_name.to_owned(),
            audience: params.audience.to_owned(),
        })
    }

    /// Configured OIDC audience retained for audit/verification.
    #[must_use]
    pub fn audience(&self) -> &str {
        &self.audience
    }

    /// Exchange the file-backed OIDC JWT for an AWS STS `SessionToken`.
    ///
    /// # Errors
    ///
    /// Returns an error if the subject token cannot be read or STS exchange fails.
    pub async fn exchange(&self) -> anyhow::Result<String> {
        let subject_token = read_subject_token(&self.subject_token_file)?;
        let form = [
            ("Action", "AssumeRoleWithWebIdentity"),
            ("Version", "2011-06-15"),
            ("RoleArn", self.role_arn.as_str()),
            ("RoleSessionName", self.role_session_name.as_str()),
            ("WebIdentityToken", subject_token.as_str()),
        ];
        let body =
            post_form_bounded(&self.client, &self.token_url, &form, "AWS", "AWS STS").await?;
        extract_xml_tag(&body, "SessionToken")
            .ok_or_else(|| anyhow::anyhow!("AWS STS response missing SessionToken"))
    }
}

/// Hardened Azure AD client-assertion WIF client.
#[derive(Debug)]
pub struct AzureWifClient {
    client: Client,
    token_url: String,
    subject_token_file: String,
    tenant_id: String,
    client_id: String,
    scope: String,
}

impl AzureWifClient {
    /// Construct a hardened Azure WIF client using the process `RUN_ENV`.
    ///
    /// # Errors
    ///
    /// Returns an error if `token_url` fails validation or the HTTP client cannot be built.
    pub fn new(params: AzureParams<'_>) -> anyhow::Result<Self> {
        Self::new_for_env(params, crate::is_hardened_process_env())
    }

    fn new_for_env(params: AzureParams<'_>, explicit_hardened: bool) -> anyhow::Result<Self> {
        let client = build_http_client_for_env(params.token_url, explicit_hardened)?;
        Ok(Self {
            client,
            token_url: params.token_url.to_owned(),
            subject_token_file: params.subject_token_file.to_owned(),
            tenant_id: params.tenant_id.to_owned(),
            client_id: params.client_id.to_owned(),
            scope: params.scope.to_owned(),
        })
    }

    fn endpoint(&self) -> String {
        format!(
            "{}/{}/oauth2/v2.0/token",
            self.token_url.trim_end_matches('/'),
            self.tenant_id.trim_matches('/')
        )
    }

    /// Exchange the file-backed client assertion JWT for an Azure `access_token`.
    ///
    /// # Errors
    ///
    /// Returns an error if the assertion cannot be read or token exchange fails.
    pub async fn exchange(&self) -> anyhow::Result<String> {
        let assertion = read_subject_token(&self.subject_token_file)?;
        let url = self.endpoint();
        let form = [
            ("client_id", self.client_id.as_str()),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            ),
            ("client_assertion", assertion.as_str()),
            ("grant_type", "client_credentials"),
            ("scope", self.scope.as_str()),
        ];
        let body = post_form_bounded(&self.client, &url, &form, "Azure", "Azure token").await?;
        parse_access_token(&body, "Azure")
    }
}

/// Hardened Google Cloud STS token-exchange WIF client.
#[derive(Debug)]
pub struct GcpWifClient {
    client: Client,
    token_url: String,
    subject_token_file: String,
    audience: String,
}

impl GcpWifClient {
    /// Construct a hardened GCP WIF client using the process `RUN_ENV`.
    ///
    /// # Errors
    ///
    /// Returns an error if `token_url` fails validation or the HTTP client cannot be built.
    pub fn new(params: GcpParams<'_>) -> anyhow::Result<Self> {
        Self::new_for_env(params, crate::is_hardened_process_env())
    }

    fn new_for_env(params: GcpParams<'_>, explicit_hardened: bool) -> anyhow::Result<Self> {
        let client = build_http_client_for_env(params.token_url, explicit_hardened)?;
        Ok(Self {
            client,
            token_url: params.token_url.to_owned(),
            subject_token_file: params.subject_token_file.to_owned(),
            audience: params.audience.to_owned(),
        })
    }

    /// Exchange the file-backed OIDC JWT for a GCP `access_token`.
    ///
    /// # Errors
    ///
    /// Returns an error if the subject token cannot be read or STS exchange fails.
    pub async fn exchange(&self) -> anyhow::Result<String> {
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
        let body =
            post_form_bounded(&self.client, &self.token_url, &form, "GCP", "GCP STS").await?;
        parse_access_token(&body, "GCP")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_http_client, extract_xml_tag, read_subject_token, resolve_workload_client,
        validate_aws_fields, validate_azure_fields, validate_gcp_fields,
        validate_token_url_for_env, AwsParams, AwsWifClient, AzureParams, AzureWifClient,
        GcpParams, GcpWifClient, WifClient, WifProvider, WorkloadClient,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn provider_parsing_and_resolve_fail_closed() {
        assert_eq!(WifProvider::parse(None).unwrap(), WifProvider::Static);
        assert_eq!(
            WifProvider::parse(Some(" static ")).unwrap(),
            WifProvider::Static
        );
        assert_eq!(WifProvider::parse(Some("AWS")).unwrap(), WifProvider::Aws);
        assert_eq!(WifProvider::parse(Some("gcp")).unwrap(), WifProvider::Gcp);
        assert_eq!(
            WifProvider::parse(Some("Azure")).unwrap(),
            WifProvider::Azure
        );
        assert!(WifProvider::parse(Some("unknown")).is_err());

        let aws = AwsParams {
            token_url: "https://sts.amazonaws.com/",
            subject_token_file: "jwt",
            role_arn: "arn:r",
            role_session_name: "s",
            audience: "aud",
        };
        let gcp = GcpParams {
            token_url: "https://sts.googleapis.com/v1/token",
            subject_token_file: "jwt",
            audience: "aud",
        };
        let az = AzureParams {
            token_url: "https://login.microsoftonline.com",
            subject_token_file: "jwt",
            tenant_id: "t",
            client_id: "c",
            scope: "s",
        };
        assert!(validate_aws_fields(aws).is_ok());
        assert!(validate_gcp_fields(gcp).is_ok());
        assert!(validate_azure_fields(az).is_ok());
        assert!(build_http_client("https://sts.amazonaws.com/").is_ok());
        assert!(matches!(
            resolve_workload_client(None, None, None, None).unwrap(),
            WorkloadClient::Static
        ));
        assert!(matches!(
            resolve_workload_client(Some("aws"), Some(aws), None, None).unwrap(),
            WorkloadClient::Cloud(WifClient::Aws(_))
        ));
        assert!(matches!(
            resolve_workload_client(Some("gcp"), None, Some(gcp), None).unwrap(),
            WorkloadClient::Cloud(WifClient::Gcp(_))
        ));
        assert!(matches!(
            resolve_workload_client(Some("azure"), None, None, Some(az)).unwrap(),
            WorkloadClient::Cloud(WifClient::Azure(_))
        ));
        assert!(resolve_workload_client(Some("aws"), None, None, None).is_err());
        assert!(resolve_workload_client(Some("gcp"), None, None, None).is_err());
        assert!(resolve_workload_client(Some("azure"), None, None, None).is_err());
    }

    #[test]
    fn token_url_rejects_plaintext_non_loopback_hardened_http_and_credentials() {
        for bad in [
            "",
            "not a url",
            "http://sts.amazonaws.com/",
            "http://10.0.0.10:8080/token",
            "https://user:pass@sts.amazonaws.com/",
            "ftp://sts.amazonaws.com/",
        ] {
            assert!(
                validate_token_url_for_env("token_url", bad, false).is_err(),
                "expected rejection for {bad}"
            );
        }
        assert!(
            validate_token_url_for_env("token_url", "https://sts.amazonaws.com/", true).unwrap()
        );
        assert!(validate_token_url_for_env("token_url", "http://127.0.0.1:8080/", true).is_err());
        assert!(!validate_token_url_for_env("token_url", "http://127.0.0.1:8080/", false).unwrap());
    }

    #[test]
    fn subject_token_and_xml_tag_helpers_handle_edge_cases() {
        let dir = tempfile::tempdir().unwrap();
        let jwt = dir.path().join("subject.jwt");
        std::fs::write(&jwt, "  tok-value \n").unwrap();
        assert_eq!(
            read_subject_token(jwt.to_str().unwrap()).unwrap(),
            "tok-value"
        );

        let empty = dir.path().join("empty.jwt");
        std::fs::write(&empty, "   \n").unwrap();
        assert!(read_subject_token(empty.to_str().unwrap()).is_err());
        assert!(read_subject_token(dir.path().join("missing.jwt").to_str().unwrap()).is_err());

        assert_eq!(
            extract_xml_tag("<SessionToken> abc </SessionToken>", "SessionToken").as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_xml_tag("<SessionToken>   </SessionToken>", "SessionToken"),
            None
        );
        assert_eq!(extract_xml_tag("<Other>abc</Other>", "SessionToken"), None);
    }

    #[tokio::test]
    async fn wif_clients_exchange_tokens_over_loopback() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let jwt_path = dir.path().join("subject.jwt");
        std::fs::write(&jwt_path, "eyJhbGciOiJSUzI1NiJ9.payload.sig\n").unwrap();
        let jwt = jwt_path.to_str().unwrap();

        for (route, body) in [
            (
                "/aws",
                "<AssumeRoleWithWebIdentityResponse><Credentials><SessionToken>aws-tok</SessionToken></Credentials></AssumeRoleWithWebIdentityResponse>",
            ),
            ("/tenant-1/oauth2/v2.0/token", r#"{"access_token":"az-tok"}"#),
            ("/gcp", r#"{"access_token":"gcp-tok"}"#),
        ] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }

        let aws_url = format!("{}/aws", server.uri());
        let aws = AwsWifClient::new_for_env(
            AwsParams {
                token_url: &aws_url,
                subject_token_file: jwt,
                role_arn: "arn:r",
                role_session_name: "s",
                audience: "sts",
            },
            false,
        )
        .unwrap();
        assert_eq!(aws.audience(), "sts");
        assert_eq!(WifClient::Aws(aws).exchange().await.unwrap(), "aws-tok");

        let az = AzureWifClient::new_for_env(
            AzureParams {
                token_url: &server.uri(),
                subject_token_file: jwt,
                tenant_id: "tenant-1",
                client_id: "cid",
                scope: "api://s/.default",
            },
            false,
        )
        .unwrap();
        assert_eq!(WifClient::Azure(az).exchange().await.unwrap(), "az-tok");

        let gcp_url = format!("{}/gcp", server.uri());
        let gcp = GcpWifClient::new_for_env(
            GcpParams {
                token_url: &gcp_url,
                subject_token_file: jwt,
                audience: "aud",
            },
            false,
        )
        .unwrap();
        assert_eq!(WifClient::Gcp(gcp).exchange().await.unwrap(), "gcp-tok");
    }

    #[tokio::test]
    async fn wif_clients_reject_oversized_malformed_and_transport_errors() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let jwt_path = dir.path().join("subject.jwt");
        std::fs::write(&jwt_path, "eyJhbGciOiJSUzI1NiJ9.payload.sig\n").unwrap();
        let jwt = jwt_path.to_str().unwrap();

        for (route, response) in [
            (
                "/oversized",
                ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 70 * 1024]),
            ),
            (
                "/bad-utf8",
                ResponseTemplate::new(200).set_body_bytes(vec![0xff_u8; 16]),
            ),
            (
                "/bad-json",
                ResponseTemplate::new(200).set_body_string("not-json"),
            ),
            (
                "/blank-tok",
                ResponseTemplate::new(200).set_body_string(r#"{"access_token":"  "}"#),
            ),
            (
                "/aws-empty",
                ResponseTemplate::new(200).set_body_string("<NoToken/>"),
            ),
        ] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(response)
                .mount(&server)
                .await;
        }

        for bad_path in [
            "/oversized",
            "/bad-utf8",
            "/bad-json",
            "/blank-tok",
            "/missing",
        ] {
            let url = format!("{}{bad_path}", server.uri());
            let bad = GcpWifClient::new_for_env(
                GcpParams {
                    token_url: &url,
                    subject_token_file: jwt,
                    audience: "aud",
                },
                false,
            )
            .unwrap();
            assert!(
                bad.exchange().await.is_err(),
                "expected error for {bad_path}"
            );
        }
        let empty_url = format!("{}/aws-empty", server.uri());
        let empty_aws = AwsWifClient::new_for_env(
            AwsParams {
                token_url: &empty_url,
                subject_token_file: jwt,
                role_arn: "arn:r",
                role_session_name: "s",
                audience: "sts",
            },
            false,
        )
        .unwrap();
        assert!(empty_aws.exchange().await.is_err());

        let dead = GcpWifClient::new_for_env(
            GcpParams {
                token_url: "http://127.0.0.1:1/gcp",
                subject_token_file: jwt,
                audience: "aud",
            },
            false,
        )
        .unwrap();
        assert!(dead.exchange().await.is_err());
    }
}
