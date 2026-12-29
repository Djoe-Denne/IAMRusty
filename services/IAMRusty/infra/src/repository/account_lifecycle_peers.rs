//! Outbound HTTP and fail-closed default adapters for IAM -> Hive / Manifesto lifecycle checks (ADR 0104, ADR 0425).

use async_trait::async_trait;
use iam_configuration::account_lifecycle::LifecyclePeerConfig;
use iam_domain::port::account_lifecycle::{
    HiveLifecycleClient, LifecyclePeerError, ManifestoLifecycleClient, PendingTransferSummary,
    ResponsibilityItem,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

const PEER_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PEER_RESPONSE_BYTES: usize = 1024 * 1024;

fn is_loopback_host(url: &reqwest::Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    )
}

fn validate_peer_base_url(raw: &str) -> Result<(String, bool), LifecyclePeerError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| LifecyclePeerError::Unavailable)?;
    let loopback = is_loopback_host(&parsed);
    match parsed.scheme() {
        "https" => Ok((trimmed.to_owned(), true)),
        "http" if loopback => Ok((trimmed.to_owned(), false)),
        _ => Err(LifecyclePeerError::Unavailable),
    }
}

/// Fail-closed default when no Hive lifecycle adapter is configured.
pub struct UnavailableHiveLifecycleClient;

#[async_trait]
impl HiveLifecycleClient for UnavailableHiveLifecycleClient {
    async fn assess_responsibilities(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn list_pending_transfers(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn cancel_pending_transfer(
        &self,
        _initiator_user_id: Uuid,
        _initiator_issuer: &str,
        _organization_id: Uuid,
        _transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn apply_account_erasure(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }
}

/// Fail-closed default when no Manifesto lifecycle adapter is configured.
pub struct UnavailableManifestoLifecycleClient;

#[async_trait]
impl ManifestoLifecycleClient for UnavailableManifestoLifecycleClient {
    async fn assess_responsibilities(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn list_pending_transfers(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn cancel_pending_transfer(
        &self,
        _initiator_user_id: Uuid,
        _initiator_issuer: &str,
        _project_id: Uuid,
        _transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }

    async fn apply_account_erasure(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        Err(LifecyclePeerError::Unavailable)
    }
}

#[derive(Serialize)]
struct PrincipalPayload<'a> {
    user_id: Uuid,
    issuer: &'a str,
}

#[derive(Serialize)]
struct CancelTransferPayload<'a> {
    initiator_user_id: Uuid,
    initiator_issuer: &'a str,
    resource_id: Uuid,
    transfer_id: Uuid,
}

#[derive(Deserialize)]
struct ResponsibilityEnvelope {
    items: Vec<ResponsibilityItem>,
}

#[derive(Deserialize)]
struct TransferEnvelope {
    transfers: Vec<PendingTransferSummary>,
}

fn build_http_client(
    config: &LifecyclePeerConfig,
    require_https: bool,
) -> Result<reqwest::Client, LifecyclePeerError> {
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .no_proxy()
        .timeout(PEER_TIMEOUT)
        .connect_timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none());
    if require_https {
        builder = builder.https_only(true);
    }
    if let Some(ca_path) = &config.ca_file {
        let bytes = std::fs::read(ca_path).map_err(|_| LifecyclePeerError::Unavailable)?;
        let certs = reqwest::Certificate::from_pem_bundle(&bytes)
            .map_err(|_| LifecyclePeerError::Unavailable)?;
        if certs.is_empty() {
            return Err(LifecyclePeerError::Unavailable);
        }
        builder = builder.tls_built_in_root_certs(false);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    if let (Some(cert_path), Some(key_path)) = (&config.client_cert_file, &config.client_key_file) {
        let mut combined = std::fs::read(cert_path).map_err(|_| LifecyclePeerError::Unavailable)?;
        combined.push(b'\n');
        combined.extend(std::fs::read(key_path).map_err(|_| LifecyclePeerError::Unavailable)?);
        let identity =
            reqwest::Identity::from_pem(&combined).map_err(|_| LifecyclePeerError::Unavailable)?;
        builder = builder.identity(identity);
    }
    builder.build().map_err(|_| LifecyclePeerError::Unavailable)
}

async fn read_bounded_bytes(mut resp: reqwest::Response) -> Result<Vec<u8>, LifecyclePeerError> {
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_PEER_RESPONSE_BYTES as u64)
    {
        return Err(LifecyclePeerError::Unavailable);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| LifecyclePeerError::Unavailable)?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_PEER_RESPONSE_BYTES {
            return Err(LifecyclePeerError::Unavailable);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn post_json<B: Serialize + Sync, R: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    body: &B,
) -> Result<R, LifecyclePeerError> {
    let resp = client
        .post(url)
        .json(body)
        .send()
        .await
        .map_err(|_| LifecyclePeerError::Unavailable)?;
    match resp.status() {
        reqwest::StatusCode::OK => {
            let bytes = read_bounded_bytes(resp).await?;
            serde_json::from_slice::<R>(&bytes).map_err(|_| LifecyclePeerError::Unavailable)
        }
        reqwest::StatusCode::CONFLICT => Err(LifecyclePeerError::TransferAlreadyEffective),
        reqwest::StatusCode::NOT_FOUND => Err(LifecyclePeerError::NotFound),
        _ => Err(LifecyclePeerError::Unavailable),
    }
}

async fn post_empty<B: Serialize + Sync>(
    client: &reqwest::Client,
    url: &str,
    body: &B,
) -> Result<(), LifecyclePeerError> {
    let resp = client
        .post(url)
        .json(body)
        .send()
        .await
        .map_err(|_| LifecyclePeerError::Unavailable)?;
    match resp.status() {
        reqwest::StatusCode::OK | reqwest::StatusCode::NO_CONTENT => Ok(()),
        reqwest::StatusCode::CONFLICT => Err(LifecyclePeerError::TransferAlreadyEffective),
        reqwest::StatusCode::NOT_FOUND => Err(LifecyclePeerError::NotFound),
        _ => Err(LifecyclePeerError::Unavailable),
    }
}

/// Standalone HTTP client targeting Hive's internal lifecycle endpoints.
pub struct HttpHiveLifecycleClient {
    base_url: String,
    client: reqwest::Client,
}

impl HttpHiveLifecycleClient {
    /// Construct a standalone Hive lifecycle HTTP client from explicit peer config.
    ///
    /// # Errors
    /// Returns [`LifecyclePeerError::Unavailable`] if the URL or TLS client cannot be constructed.
    pub fn from_config(config: &LifecyclePeerConfig) -> Result<Self, LifecyclePeerError> {
        let raw = config
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(LifecyclePeerError::Unavailable)?;
        let (base_url, require_https) = validate_peer_base_url(raw)?;
        let client = build_http_client(config, require_https)?;
        Ok(Self { base_url, client })
    }
}

#[async_trait]
impl HiveLifecycleClient for HttpHiveLifecycleClient {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        let url = format!(
            "{}/hive/internal/account-lifecycle/v1/responsibilities",
            self.base_url
        );
        let env: ResponsibilityEnvelope =
            post_json(&self.client, &url, &PrincipalPayload { user_id, issuer }).await?;
        Ok(env.items)
    }

    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        let url = format!(
            "{}/hive/internal/account-lifecycle/v1/pending-transfers",
            self.base_url
        );
        let env: TransferEnvelope =
            post_json(&self.client, &url, &PrincipalPayload { user_id, issuer }).await?;
        Ok(env.transfers)
    }

    async fn cancel_pending_transfer(
        &self,
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        organization_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        let url = format!(
            "{}/hive/internal/account-lifecycle/v1/cancel-transfer",
            self.base_url
        );
        post_empty(
            &self.client,
            &url,
            &CancelTransferPayload {
                initiator_user_id,
                initiator_issuer,
                resource_id: organization_id,
                transfer_id,
            },
        )
        .await
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        let url = format!(
            "{}/hive/internal/account-lifecycle/v1/erasure",
            self.base_url
        );
        post_empty(&self.client, &url, &PrincipalPayload { user_id, issuer }).await
    }
}

/// Standalone HTTP client targeting Manifesto's internal lifecycle endpoints.
pub struct HttpManifestoLifecycleClient {
    base_url: String,
    client: reqwest::Client,
}

impl HttpManifestoLifecycleClient {
    /// Construct a standalone Manifesto lifecycle HTTP client from explicit peer config.
    ///
    /// # Errors
    /// Returns [`LifecyclePeerError::Unavailable`] if the URL or TLS client cannot be constructed.
    pub fn from_config(config: &LifecyclePeerConfig) -> Result<Self, LifecyclePeerError> {
        let raw = config
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(LifecyclePeerError::Unavailable)?;
        let (base_url, require_https) = validate_peer_base_url(raw)?;
        let client = build_http_client(config, require_https)?;
        Ok(Self { base_url, client })
    }
}

#[async_trait]
impl ManifestoLifecycleClient for HttpManifestoLifecycleClient {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        let url = format!(
            "{}/manifesto/internal/account-lifecycle/v1/responsibilities",
            self.base_url
        );
        let env: ResponsibilityEnvelope =
            post_json(&self.client, &url, &PrincipalPayload { user_id, issuer }).await?;
        Ok(env.items)
    }

    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        let url = format!(
            "{}/manifesto/internal/account-lifecycle/v1/pending-transfers",
            self.base_url
        );
        let env: TransferEnvelope =
            post_json(&self.client, &url, &PrincipalPayload { user_id, issuer }).await?;
        Ok(env.transfers)
    }

    async fn cancel_pending_transfer(
        &self,
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        project_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        let url = format!(
            "{}/manifesto/internal/account-lifecycle/v1/cancel-transfer",
            self.base_url
        );
        post_empty(
            &self.client,
            &url,
            &CancelTransferPayload {
                initiator_user_id,
                initiator_issuer,
                resource_id: project_id,
                transfer_id,
            },
        )
        .await
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        let url = format!(
            "{}/manifesto/internal/account-lifecycle/v1/erasure",
            self.base_url
        );
        post_empty(&self.client, &url, &PrincipalPayload { user_id, issuer }).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HttpHiveLifecycleClient, HttpManifestoLifecycleClient, UnavailableHiveLifecycleClient,
        UnavailableManifestoLifecycleClient,
    };
    use iam_configuration::account_lifecycle::LifecyclePeerConfig;
    use iam_domain::port::account_lifecycle::{
        HiveLifecycleClient, LifecyclePeerError, ManifestoLifecycleClient,
    };
    use serde_json::json;
    use uuid::Uuid;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn unavailable_clients_fail_closed_and_non_loopback_http_is_rejected() {
        let uid = Uuid::new_v4();
        let hive = UnavailableHiveLifecycleClient;
        assert_eq!(
            hive.assess_responsibilities(uid, "https://iam.test").await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            hive.list_pending_transfers(uid, "https://iam.test").await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            hive.cancel_pending_transfer(uid, "https://iam.test", uid, uid)
                .await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            hive.apply_account_erasure(uid, "https://iam.test").await,
            Err(LifecyclePeerError::Unavailable)
        );

        let manifesto = UnavailableManifestoLifecycleClient;
        assert_eq!(
            manifesto
                .assess_responsibilities(uid, "https://iam.test")
                .await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            manifesto
                .list_pending_transfers(uid, "https://iam.test")
                .await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            manifesto
                .cancel_pending_transfer(uid, "https://iam.test", uid, uid)
                .await,
            Err(LifecyclePeerError::Unavailable)
        );
        assert_eq!(
            manifesto
                .apply_account_erasure(uid, "https://iam.test")
                .await,
            Err(LifecyclePeerError::Unavailable)
        );

        let non_loopback = LifecyclePeerConfig {
            url: Some("http://hive.internal:8082".into()),
            ..LifecyclePeerConfig::default()
        };
        assert!(HttpHiveLifecycleClient::from_config(&non_loopback).is_err());
        assert!(HttpManifestoLifecycleClient::from_config(&non_loopback).is_err());
    }

    #[tokio::test]
    async fn http_hive_client_round_trips_wire_routes_and_maps_errors() {
        let server = MockServer::start().await;
        let uid = Uuid::new_v4();
        let cfg = LifecyclePeerConfig {
            url: Some(server.uri()),
            ..LifecyclePeerConfig::default()
        };
        let hive = HttpHiveLifecycleClient::from_config(&cfg).expect("hive client");

        Mock::given(method("POST"))
            .and(path("/hive/internal/account-lifecycle/v1/responsibilities"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": [] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(
                "/hive/internal/account-lifecycle/v1/pending-transfers",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "transfers": [] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/hive/internal/account-lifecycle/v1/cancel-transfer"))
            .respond_with(ResponseTemplate::new(409))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/hive/internal/account-lifecycle/v1/erasure"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        assert_eq!(
            hive.assess_responsibilities(uid, "https://iam.test")
                .await
                .expect("hive resp"),
            []
        );
        assert_eq!(
            hive.list_pending_transfers(uid, "https://iam.test")
                .await
                .expect("hive tr"),
            []
        );
        assert_eq!(
            hive.cancel_pending_transfer(uid, "https://iam.test", uid, uid)
                .await,
            Err(LifecyclePeerError::TransferAlreadyEffective)
        );
        hive.apply_account_erasure(uid, "https://iam.test")
            .await
            .expect("hive erasure");
    }

    #[tokio::test]
    async fn http_manifesto_client_round_trips_wire_routes_and_maps_errors() {
        let server = MockServer::start().await;
        let uid = Uuid::new_v4();
        let cfg = LifecyclePeerConfig {
            url: Some(server.uri()),
            ..LifecyclePeerConfig::default()
        };
        let manifesto = HttpManifestoLifecycleClient::from_config(&cfg).expect("manifesto client");

        Mock::given(method("POST"))
            .and(path(
                "/manifesto/internal/account-lifecycle/v1/responsibilities",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": [] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(
                "/manifesto/internal/account-lifecycle/v1/pending-transfers",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "transfers": [] })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(
                "/manifesto/internal/account-lifecycle/v1/cancel-transfer",
            ))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/manifesto/internal/account-lifecycle/v1/erasure"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        assert_eq!(
            manifesto
                .assess_responsibilities(uid, "https://iam.test")
                .await
                .expect("man resp"),
            []
        );
        assert_eq!(
            manifesto
                .list_pending_transfers(uid, "https://iam.test")
                .await
                .expect("man tr"),
            []
        );
        assert_eq!(
            manifesto
                .cancel_pending_transfer(uid, "https://iam.test", uid, uid)
                .await,
            Err(LifecyclePeerError::NotFound)
        );
        manifesto
            .apply_account_erasure(uid, "https://iam.test")
            .await
            .expect("man erasure");
    }

    #[test]
    fn http_peer_clients_accept_valid_rustls_mtls_pem_material_and_reject_empty_ca() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let dir = tempfile::tempdir().expect("tempdir");
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("cert");
        let ca_path = dir.path().join("ca.crt");
        let cert_path = dir.path().join("client.crt");
        let key_path = dir.path().join("client.key");
        let empty_ca = dir.path().join("empty.crt");
        std::fs::write(&ca_path, cert.cert.pem()).expect("ca");
        std::fs::write(&cert_path, cert.cert.pem()).expect("cert");
        std::fs::write(&key_path, cert.key_pair.serialize_pem()).expect("key");
        std::fs::write(&empty_ca, b"").expect("empty");

        let valid = LifecyclePeerConfig {
            url: Some("https://hive.internal:8443".to_owned()),
            ca_file: Some(ca_path),
            client_cert_file: Some(cert_path.clone()),
            client_key_file: Some(key_path.clone()),
            token_file: None,
        };
        assert!(HttpHiveLifecycleClient::from_config(&valid).is_ok());
        assert!(HttpManifestoLifecycleClient::from_config(&valid).is_ok());

        let invalid = LifecyclePeerConfig {
            url: Some("https://hive.internal:8443".to_owned()),
            ca_file: Some(empty_ca),
            client_cert_file: Some(cert_path),
            client_key_file: Some(key_path),
            token_file: None,
        };
        assert!(HttpHiveLifecycleClient::from_config(&invalid).is_err());
    }
}
