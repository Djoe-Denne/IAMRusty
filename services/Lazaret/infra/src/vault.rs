//! OpenBao/Vault HTTP KV v2 adapter.

use apparatus_contracts::MAX_PAYLOAD_BYTES;
use async_trait::async_trait;
use lazaret_domain::{parse_secret_reference, SecretError, SecretResolver};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::Client;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;
use zeroize::Zeroizing;

/// Vault/OpenBao KV v2 resolver (`GET /v1/{mount}/data/{path}`).
#[derive(Clone)]
pub struct VaultHttpSecretResolver {
    client: Client,
    base_url: String,
    token: Zeroizing<String>,
    token_file: Option<PathBuf>,
    mount: String,
}

impl VaultHttpSecretResolver {
    /// `base_url` is scheme+host+port with no trailing slash.
    ///
    /// # Errors
    ///
    /// Returns [`SecretError::ResolveFailed`] if the HTTP client cannot be built.
    pub fn new(
        base_url: impl Into<String>,
        token: impl Into<String>,
        mount: impl Into<String>,
    ) -> Result<Self, SecretError> {
        Self::with_ca_bundle(base_url, token, mount, None)
    }

    /// Construct a resolver with an optional explicit PEM CA bundle.
    ///
    /// Requires `https://`, except literal loopback IP addresses (`127.0.0.1`
    /// or `[::1]`) when no CA bundle is configured (local test fixtures only).
    ///
    /// # Errors
    /// Returns an expurgated error for non-HTTPS endpoints, unreadable/invalid CA material, or client configuration.
    pub fn with_ca_bundle(
        base_url: impl Into<String>,
        token: impl Into<String>,
        mount: impl Into<String>,
        ca_cert_path: Option<&str>,
    ) -> Result<Self, SecretError> {
        let base_url = validate_vault_base_url(&base_url.into(), ca_cert_path.is_some())?;
        let mut builder = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(path) = ca_cert_path {
            let pem = std::fs::read(path).map_err(|_| SecretError::ResolveFailed)?;
            let certificates = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|_| SecretError::ResolveFailed)?;
            if certificates.is_empty() {
                return Err(SecretError::ResolveFailed);
            }
            for certificate in certificates {
                builder = builder.add_root_certificate(certificate);
            }
        }
        let client = builder.build().map_err(|_| SecretError::ResolveFailed)?;
        Ok(Self {
            client,
            base_url,
            token: Zeroizing::new(token.into()),
            token_file: None,
            mount: mount.into(),
        })
    }

    /// Construct a resolver that re-reads a short-lived `OpenBao` token from `token_file`
    /// on each resolution so token leases rotate cleanly without service restarts.
    ///
    /// # Errors
    /// Returns [`SecretError::ResolveFailed`] when endpoint/CA validation or client setup fails.
    pub fn with_token_file(
        base_url: impl Into<String>,
        token_file: impl Into<PathBuf>,
        mount: impl Into<String>,
        ca_cert_path: Option<&str>,
    ) -> Result<Self, SecretError> {
        let mut resolver = Self::with_ca_bundle(base_url, String::new(), mount, ca_cert_path)?;
        resolver.token_file = Some(token_file.into());
        Ok(resolver)
    }

    fn current_token(&self) -> Result<Zeroizing<String>, SecretError> {
        if let Some(path) = &self.token_file {
            let raw = std::fs::read_to_string(path).map_err(|_| SecretError::ResolveFailed)?;
            let trimmed = raw.trim().to_owned();
            if trimmed.is_empty() {
                return Err(SecretError::ResolveFailed);
            }
            return Ok(Zeroizing::new(trimmed));
        }
        if self.token.is_empty() {
            return Err(SecretError::ResolveFailed);
        }
        Ok(self.token.clone())
    }
}

fn validate_vault_base_url(raw: &str, has_ca_bundle: bool) -> Result<String, SecretError> {
    let trimmed = raw.trim();
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| SecretError::ResolveFailed)?;
    if !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(SecretError::ResolveFailed);
    }
    let is_loopback_ip = parsed
        .host_str()
        .and_then(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| ip.is_loopback());
    let allowed = parsed.scheme() == "https"
        || (parsed.scheme() == "http" && !has_ca_bundle && is_loopback_ip);
    if !allowed {
        return Err(SecretError::ResolveFailed);
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

#[derive(Deserialize)]
struct VaultReadBody {
    data: VaultDataEnvelope,
}

#[derive(Deserialize)]
struct VaultDataEnvelope {
    data: serde_json::Map<String, serde_json::Value>,
}

#[async_trait]
impl SecretResolver for VaultHttpSecretResolver {
    async fn resolve(&self, reference: &str) -> Result<Vec<u8>, SecretError> {
        let (path, field) = parse_secret_reference(reference)?;
        let active_token = self.current_token()?;
        let encoded_path = encode_vault_path(path);
        let url = format!("{}/v1/{}/data/{encoded_path}", self.base_url, self.mount);
        let mut headers = HeaderMap::new();
        let token =
            HeaderValue::from_str(active_token.as_str()).map_err(|_| SecretError::ResolveFailed)?;
        headers.insert("X-Vault-Token", token);
        let mut response = self
            .client
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|_| SecretError::ResolveFailed)?;
        if !response.status().is_success() {
            return Err(SecretError::ResolveFailed);
        }
        if let Some(len) = response.content_length() {
            let n = usize::try_from(len).map_err(|_| SecretError::ResolveFailed)?;
            if n > MAX_PAYLOAD_BYTES {
                return Err(SecretError::ResolveFailed);
            }
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| SecretError::ResolveFailed)?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_PAYLOAD_BYTES {
                return Err(SecretError::ResolveFailed);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: VaultReadBody =
            serde_json::from_slice(&bytes).map_err(|_| SecretError::ResolveFailed)?;
        let value = body
            .data
            .data
            .get(field)
            .and_then(serde_json::Value::as_str)
            .ok_or(SecretError::ResolveFailed)?;
        Ok(value.as_bytes().to_vec())
    }
}

fn encode_vault_path(path: &str) -> String {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| urlencoding::encode(segment).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::VaultHttpSecretResolver;

    #[test]
    fn explicit_ca_must_be_readable_and_valid() {
        let empty = tempfile::NamedTempFile::new().expect("CA file");
        assert!(VaultHttpSecretResolver::with_ca_bundle(
            "https://openbao.invalid",
            "private-test-bearer",
            "secret",
            Some(empty.path().to_str().expect("path")),
        )
        .is_err());
        assert!(VaultHttpSecretResolver::with_ca_bundle(
            "https://openbao.invalid",
            "private-test-bearer",
            "secret",
            Some("missing-openbao-ca.pem"),
        )
        .is_err());
    }

    #[test]
    fn rejects_non_https_remote_and_malformed_vault_urls() {
        assert!(
            VaultHttpSecretResolver::new("https://openbao.internal:8200", "tok", "secret").is_ok()
        );
        assert!(VaultHttpSecretResolver::new("http://127.0.0.1:8200", "tok", "secret").is_ok());
        assert!(VaultHttpSecretResolver::new("http://[::1]:8200", "tok", "secret").is_ok());
        for bad in [
            "http://openbao:8200",
            "http://localhost:8200",
            "http://10.0.0.5:8200",
            "https://user:pass@openbao.internal:8200",
            "https://openbao.internal:8200?foo=bar",
            "https://openbao.internal:8200#frag",
            "ftp://openbao.internal:8200",
        ] {
            assert!(
                VaultHttpSecretResolver::new(bad, "tok", "secret").is_err(),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn token_file_reloads_rotated_tokens_and_rejects_empty_or_missing_files() {
        let tmp = tempfile::NamedTempFile::new().expect("token file");
        std::fs::write(tmp.path(), "lease-token-v1\n").expect("write v1");
        let resolver = VaultHttpSecretResolver::with_token_file(
            "https://openbao.internal:8200",
            tmp.path(),
            "secret",
            None,
        )
        .expect("resolver");
        assert_eq!(
            resolver.current_token().expect("v1").as_str(),
            "lease-token-v1"
        );

        std::fs::write(tmp.path(), "lease-token-v2\n").expect("write v2");
        assert_eq!(
            resolver.current_token().expect("v2").as_str(),
            "lease-token-v2"
        );

        std::fs::write(tmp.path(), "   \n").expect("write empty");
        assert!(resolver.current_token().is_err());

        let missing = VaultHttpSecretResolver::with_token_file(
            "https://openbao.internal:8200",
            "missing-openbao-token.txt",
            "secret",
            None,
        )
        .expect("missing-file resolver");
        assert!(missing.current_token().is_err());

        let empty_static =
            VaultHttpSecretResolver::new("https://openbao.internal:8200", "", "secret")
                .expect("empty static");
        assert!(empty_static.current_token().is_err());
        let non_empty_static =
            VaultHttpSecretResolver::new("https://openbao.internal:8200", "tok", "secret")
                .expect("static");
        assert_eq!(
            non_empty_static.current_token().expect("tok").as_str(),
            "tok"
        );
    }
}
