//! IAM service specific configuration
//!
//! This crate provides IAM-specific configuration structures including federated `IdP`
//! connectors and JWT configuration, while re-exporting core configuration utilities from rustycog-config.

pub mod account_lifecycle;
pub mod directory_enrollment;
pub mod password;

// Re-export core configuration from rustycog-config
pub use rustycog::config::{
    clear_all_caches, generate_default_config_toml, load_config_fresh, load_config_part,
    load_config_with_cache, AuthConfig, CommandConfig, CommandRetryConfig, ConfigError,
    DatabaseConfig, DatabaseCredentials, KafkaConfig, LoggingConfig, QueueConfig, ScalewayConfig,
    ServerConfig, SqsConfig,
};

use rustycog::config::{
    ConfigCache, ConfigLoader, HasDbConfig, HasLoggingConfig, HasQueueConfig, HasScalewayConfig,
    HasServerConfig,
};

pub use rustycog::logger::setup_logging;
use serde::{Deserialize, Serialize};
use std::fs;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use tracing::debug;

mod browser;
mod idp;
mod work_connection;
pub use browser::{BrowserLinkConfig, BrowserSecret, BrowserSessionConfig};
pub use idp::{IdpConfig, IdpConnectorConfig, IdpRedirectFlow};
pub use work_connection::{WorkConnectionConfig, WorkConnectionVersion, WorkProtocol};
pub mod security;
pub use security::{
    AuthRateLimitConfig, OAuthStateSecret, SecurityConfig, SecurityMode, TrustedAuthProxy,
};

use thiserror::Error;

/// Secret management errors
#[derive(Debug, Error)]
pub enum SecretError {
    #[error("Failed to read secret file: {0}")]
    FileReadError(String),
    #[error("Invalid secret format: {0}")]
    InvalidFormat(String),
    #[error("Secret not found: {0}")]
    NotFound(String),
}

/// Secret storage configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum SecretStorage {
    /// Plain text secret (for backward compatibility)
    #[serde(rename = "plain")]
    PlainText {
        /// The plain text secret value
        value: String,
    },
    /// PEM file-based secrets
    #[serde(rename = "pem_file")]
    PemFile {
        /// Path to the private key file
        private_key_path: String,
        /// Path to the public key file
        public_key_path: String,
        /// Optional key ID for JWKS
        key_id: Option<String>,
    },
    /// `HashiCorp` Vault (future implementation)
    #[serde(rename = "vault")]
    Vault {
        /// Vault server URL
        url: String,
        /// Secret path in vault
        secret_path: String,
        /// Authentication token
        token: String,
    },
    /// Google Cloud Secret Manager (future implementation)
    #[serde(rename = "gcp_secret_manager")]
    GcpSecretManager {
        /// GCP project ID
        project_id: String,
        /// Secret name for private key
        private_key_secret: String,
        /// Secret name for public key
        public_key_secret: String,
    },
}

/// Resolved JWT secrets
#[derive(Debug, Clone)]
pub enum JwtSecret {
    /// HMAC secret
    Hmac(String),
    /// RSA key pair
    Rsa {
        private_key: String,
        public_key: String,
        key_id: String,
    },
}

impl SecretStorage {
    /// Resolve the secret from the configured storage
    ///
    /// # Errors
    ///
    /// Returns [`SecretError`] if a PEM file cannot be read or the secret format is invalid.
    pub fn resolve(&self) -> Result<JwtSecret, SecretError> {
        match self {
            Self::PlainText { value } => {
                tracing::debug!("Resolving plain text JWT secret (length: {})", value.len());
                Ok(JwtSecret::Hmac(value.clone()))
            }
            Self::PemFile {
                private_key_path,
                public_key_path,
                key_id,
            } => {
                tracing::info!(
                    "Resolving PEM file-based JWT secret from private_key_path='{}', public_key_path='{}', key_id={:?}",
                    private_key_path,
                    public_key_path,
                    key_id
                );

                tracing::debug!("Reading private key from: {}", private_key_path);
                let private_key = fs::read_to_string(private_key_path).map_err(|e| {
                    tracing::error!(
                        "Failed to read private key from {}: {}",
                        private_key_path,
                        e
                    );
                    SecretError::FileReadError(format!(
                        "Failed to read private key from {private_key_path}: {e}"
                    ))
                })?;
                tracing::debug!(
                    "Successfully read private key ({} bytes)",
                    private_key.len()
                );

                tracing::debug!("Reading public key from: {}", public_key_path);
                let public_key = fs::read_to_string(public_key_path).map_err(|e| {
                    tracing::error!("Failed to read public key from {}: {}", public_key_path, e);
                    SecretError::FileReadError(format!(
                        "Failed to read public key from {public_key_path}: {e}"
                    ))
                })?;
                tracing::debug!("Successfully read public key ({} bytes)", public_key.len());

                let key_id = key_id.clone().unwrap_or_else(|| "default".to_string());
                tracing::info!("Successfully resolved RSA key pair with key_id: {}", key_id);

                Ok(JwtSecret::Rsa {
                    private_key,
                    public_key,
                    key_id,
                })
            }
            Self::Vault { .. } => {
                tracing::warn!("Vault secret storage requested but not yet implemented");
                Err(SecretError::InvalidFormat(
                    "Vault secret storage not yet implemented".to_string(),
                ))
            }
            Self::GcpSecretManager { .. } => {
                tracing::warn!("GCP Secret Manager requested but not yet implemented");
                Err(SecretError::InvalidFormat(
                    "GCP Secret Manager not yet implemented".to_string(),
                ))
            }
        }
    }
}

/// JWT configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtConfig {
    /// JWT secret storage configuration (PEM for RS256 issuance; plain only for HS256 tests).
    pub secret: SecretStorage,
    /// Access token expiration time in seconds (default: 15 minutes)
    #[serde(default = "default_jwt_expiration")]
    pub expiration_seconds: u64,
    /// JWT issuer claim (HS256 / legacy). Production RS256 uses [`Self::platform_issuer`].
    #[serde(default = "default_jwt_issuer")]
    pub issuer: String,
    /// JWT audience claim
    #[serde(default = "default_jwt_audience")]
    pub audience: String,
    /// Public base URL of the platform (no trailing slash). Issuers are derived from this.
    #[serde(default = "default_public_base_url")]
    pub public_base_url: String,
    /// JWKS URL for the HTTP verifier (typically `{public_base_url}/iam/.well-known/jwks.json`).
    #[serde(default)]
    pub jwks_url: Option<String>,
    /// Allowed verify algorithms for IAM's own `UserIdExtractor`.
    /// Empty → RS256-only when `jwks_url` is set.
    #[serde(default)]
    pub allowed_algorithms: Vec<String>,
    /// HMAC secret for OAuth state (must not be the JWT secret)
    #[serde(default = "default_oauth_state_secret")]
    pub oauth_state_secret: String,
    /// Optional `OpenBao` / Vault Transit base URL for org-signer mint + probe.
    #[serde(default)]
    pub transit_url: Option<String>,
    /// Optional Transit token (`StaticCredential` secret). Prefer env / secret inject.
    #[serde(default)]
    pub transit_token: Option<String>,
    /// Optional OIDC WIF / static workload identity (ADR-0307). Absent → static.
    #[serde(default)]
    pub workload: Option<WorkloadIdentityConfig>,
    /// Signing backend override: `pem` | `transit` | `remote` (ADR-0309).
    #[serde(default)]
    pub backend: Option<String>,
    /// Alias of [`Self::backend`] (`provider = "remote"` also selects remote HTTP).
    #[serde(default)]
    pub provider: Option<String>,
    /// Remote Sign / `GetPublicKey` endpoint (`ADR-0309`). Absent → PEM / Transit default.
    #[serde(default)]
    pub remote: Option<RemoteSignerConfig>,
    /// Platform Transit binding; absence/zero is never an implicit latest pin.
    #[serde(default)]
    pub platform_transit: Option<PlatformTransitConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlatformTransitConfig {
    pub provider_key_ref: String,
    pub provider_key_version: u32,
    pub credential_ref: String,
}

/// `[jwt.remote]` — HTTP remote signer (digest only; no private key).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct RemoteSignerConfig {
    /// Base URL (`POST {url}/sign`, `GET {url}/keys/{key_id}`).
    #[serde(default)]
    pub url: String,
    /// Opaque remote key id (never a private key).
    #[serde(default)]
    pub key_id: String,
    /// Optional static secret for [`crate::JwtConfig::workload`] fallback.
    #[serde(default)]
    pub token: Option<String>,
}

/// Cloud WIF / static workload identity selection (ADR-0307).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct WorkloadIdentityConfig {
    /// `static` | `aws` | `gcp` | `azure`. Absent → static.
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub aws: Option<AwsWorkloadConfig>,
    #[serde(default)]
    pub gcp: Option<GcpWorkloadConfig>,
    #[serde(default)]
    pub azure: Option<AzureWorkloadConfig>,
}

/// AWS STS `AssumeRoleWithWebIdentity` WIF parameters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AwsWorkloadConfig {
    pub token_url: String,
    pub subject_token_file: String,
    pub role_arn: String,
    pub role_session_name: String,
    pub audience: String,
}

/// GCP STS token-exchange WIF parameters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GcpWorkloadConfig {
    pub token_url: String,
    pub subject_token_file: String,
    pub audience: String,
}

/// Azure AD client-assertion WIF parameters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AzureWorkloadConfig {
    pub token_url: String,
    pub subject_token_file: String,
    pub tenant_id: String,
    pub client_id: String,
    pub scope: String,
}

impl JwtConfig {
    /// Return the platform Transit binding when `backend`/`provider` is `transit`.
    ///
    /// # Errors
    ///
    /// Returns [`SecretError::InvalidFormat`] if Transit is selected but the
    /// binding, key version, credential, or endpoint is missing or empty.
    pub fn platform_transit_binding(&self) -> Result<Option<&PlatformTransitConfig>, SecretError> {
        if !self
            .signing_backend()
            .is_some_and(|backend| backend.eq_ignore_ascii_case("transit"))
        {
            return Ok(None);
        }
        let binding = self.platform_transit.as_ref().ok_or_else(|| {
            SecretError::InvalidFormat("explicit platform Transit binding required".into())
        })?;
        if binding.provider_key_version == 0
            || binding.provider_key_ref.trim().is_empty()
            || binding.credential_ref.trim().is_empty()
            || !(self
                .transit_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
                || matches!(&self.secret, SecretStorage::Vault { url, .. } if !url.trim().is_empty()))
        {
            return Err(SecretError::InvalidFormat(
                "invalid platform Transit binding".into(),
            ));
        }
        Ok(Some(binding))
    }

    /// Validate provider selection without resolving/reading any private secret.
    ///
    /// # Errors
    ///
    /// Returns [`SecretError::InvalidFormat`] if the selected backend, secret
    /// storage, or endpoint is incompatible with `mode`.
    pub fn validate_signing_security(&self, mode: SecurityMode) -> Result<(), SecretError> {
        if let Some(remote) = self.remote_http_endpoint()? {
            validate_remote_signer_endpoint(&remote.url, &remote.key_id, mode)?;
            if !self.remote_workload_usable(remote) {
                return Err(SecretError::InvalidFormat(
                    "invalid remote signer workload configuration".into(),
                ));
            }
            if mode == SecurityMode::Verified
                && self
                    .allowed_algorithms
                    .iter()
                    .any(|algorithm| !algorithm.trim().eq_ignore_ascii_case("RS256"))
            {
                return Err(SecretError::InvalidFormat(
                    "verified remote signer requires RS256 only".into(),
                ));
            }
        }
        // Delegated RS256 may leave PEM storage entirely unused. Asking the
        // HMAC resolver to consume that PEM instead would read private RSA
        // before discovering it is not an independent legacy HMAC secret.
        if matches!(self.secret, SecretStorage::PemFile { .. })
            && self
                .allowed_algorithms
                .iter()
                // D-1R-N: normalize exactly like the effective SDK resolver
                // (trim + ASCII case) so padded/lowercase HS256 aliases cannot
                // slip past the delegated guard into the lazy PEM/HMAC callback.
                .any(|alg| alg.trim().eq_ignore_ascii_case("HS256"))
            && (self.platform_transit_binding()?.is_some() || self.remote_is_requested())
        {
            return Err(SecretError::InvalidFormat(
                "invalid delegated signing secret configuration".into(),
            ));
        }
        if self.platform_transit_binding()?.is_some() {
            let url = self
                .transit_url
                .as_deref()
                .or(match &self.secret {
                    SecretStorage::Vault { url, .. } => Some(url.as_str()),
                    _ => None,
                })
                .ok_or_else(|| SecretError::InvalidFormat("Transit endpoint required".into()))?;
            if mode == SecurityMode::Verified && !url.starts_with("https://") {
                return Err(SecretError::InvalidFormat(
                    "verified Transit requires HTTPS".into(),
                ));
            }
            return Ok(());
        }
        if self.remote_is_requested() {
            self.remote_http_endpoint()?;
            return Ok(());
        }
        if self.uses_rsa() && !mode.allows_local_pem() {
            return Err(SecretError::InvalidFormat(
                "private PEM provider forbidden in verified mode".into(),
            ));
        }
        Ok(())
    }
    /// Resolve the JWT secret from the configured storage
    ///
    /// # Errors
    ///
    /// Returns [`SecretError`] if the configured storage cannot be resolved.
    pub fn resolve_secret(&self) -> Result<JwtSecret, SecretError> {
        self.secret.resolve()
    }

    /// Get the resolved secret as a string (for HMAC compatibility)
    /// This method provides backward compatibility for HMAC-based JWT services
    ///
    /// # Errors
    ///
    /// Returns [`SecretError`] if the secret cannot be resolved or is an RSA key pair.
    pub fn get_secret_string(&self) -> Result<String, SecretError> {
        match self.resolve_secret()? {
            JwtSecret::Hmac(secret) => Ok(secret),
            JwtSecret::Rsa { .. } => Err(SecretError::InvalidFormat(
                "Cannot convert RSA key pair to HMAC secret string".to_string(),
            )),
        }
    }

    /// Check if the configuration uses RSA keys
    #[must_use]
    pub fn uses_rsa(&self) -> bool {
        matches!(self.secret, SecretStorage::PemFile { .. })
            || self.remote_is_requested()
            || self
                .signing_backend()
                .is_some_and(|backend| backend.eq_ignore_ascii_case("transit"))
    }

    /// Check if the configuration uses HMAC
    #[must_use]
    pub const fn uses_hmac(&self) -> bool {
        matches!(self.secret, SecretStorage::PlainText { .. })
    }

    /// Create a `JwtAlgorithm` from this configuration
    /// This method bridges the configuration with the JWT encoder implementation
    ///
    /// # Errors
    ///
    /// Returns [`SecretError`] if the JWT secret cannot be resolved.
    pub fn create_jwt_algorithm(&self) -> Result<JwtAlgorithm, SecretError> {
        match self.resolve_secret()? {
            JwtSecret::Hmac(secret) => Ok(JwtAlgorithm::HS256(secret)),
            JwtSecret::Rsa {
                private_key,
                public_key,
                key_id,
            } => Ok(JwtAlgorithm::RS256(JwtKeyPair {
                private_key,
                public_key,
                kid: key_id,
            })),
        }
    }

    /// Auth config for rustycog-http `UserIdExtractor` (RS256 JWKS + optional HS256 window).
    ///
    /// Production / default: `allowed_algorithms=["RS256"]`, `jwks_url` set, no HS256 secret.
    /// IAM constructs a URL-backed verifier without boot-time I/O; bearer requests
    /// refresh the authoritative publisher instead of pinning a bootstrap snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`SecretError`] if neither JWKS nor valid HS256 material is configured.
    /// RS256-only verification does not resolve any private PEM material.
    pub fn http_verifier_auth(&self) -> Result<AuthConfig, SecretError> {
        let mut auth = AuthConfig::default();
        auth.jwt.audience = Some(self.audience.clone());

        let jwks_url = self.effective_jwks_url();
        if let Some(url) = jwks_url {
            auth.jwt.jwks_url = Some(url);
            auth.jwt.allowed_algorithms = if self.allowed_algorithms.is_empty() {
                vec!["RS256".to_string()]
            } else {
                self.allowed_algorithms.clone()
            };
            // Seed installation requires the trusted platform issuer. The SDK
            // has one issuer field: never overwrite an independent HS256 issuer
            // to make a mixed migration window appear representable.
            if auth.jwt.allowed_algorithms.iter().any(|a| a == "HS256") {
                if let Ok(JwtSecret::Hmac(secret)) = self.resolve_secret() {
                    auth.jwt.hs256_secret = Some(secret);
                    auth.jwt.issuer = Some(self.issuer.clone());
                }
            } else if auth.jwt.allowed_algorithms.iter().any(|a| a == "RS256") {
                auth.jwt.issuer = Some(self.platform_issuer());
            }
            return Ok(auth);
        }

        // Legacy HS256-only path (tests that have not migrated yet).
        if self.uses_rsa() {
            return Err(SecretError::InvalidFormat(
                "RS256 issuer requires a JWKS authority URL".into(),
            ));
        }
        match self.resolve_secret()? {
            JwtSecret::Hmac(secret) => {
                auth.jwt.hs256_secret = Some(secret);
                auth.jwt.issuer = Some(self.issuer.clone());
                auth.jwt.allowed_algorithms = vec!["HS256".to_string()];
                Ok(auth)
            }
            JwtSecret::Rsa { .. } => Err(SecretError::InvalidFormat(
                "RS256 issuer requires jwks_url (or public_base_url) for UserIdExtractor"
                    .to_string(),
            )),
        }
    }

    /// Platform issuer URL: `{public_base_url}/iam`.
    #[must_use]
    pub fn platform_issuer(&self) -> String {
        format!("{}/iam", self.public_base_url.trim_end_matches('/'))
    }

    /// Organization issuer URL: `{public_base_url}/iam/orgs/{slug}`.
    #[must_use]
    pub fn organization_issuer(&self, org_slug: &str) -> String {
        format!("{}/orgs/{org_slug}", self.platform_issuer())
    }

    /// Signing backend string (`backend` then `provider`).
    #[must_use]
    pub fn signing_backend(&self) -> Option<&str> {
        self.backend
            .as_deref()
            .or(self.provider.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn remote_workload_usable(&self, remote: &RemoteSignerConfig) -> bool {
        let workload = self.workload.as_ref();
        let provider = workload
            .and_then(|workload| workload.provider.as_deref())
            .unwrap_or("static")
            .trim()
            .to_ascii_lowercase();
        let populated = |fields: &[&str]| fields.iter().all(|field| !field.trim().is_empty());
        match provider.as_str() {
            "" | "static" => remote
                .token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty()),
            "aws" => workload
                .and_then(|workload| workload.aws.as_ref())
                .is_some_and(|config| {
                    populated(&[
                        &config.token_url,
                        &config.subject_token_file,
                        &config.role_arn,
                        &config.role_session_name,
                        &config.audience,
                    ])
                }),
            "gcp" => workload
                .and_then(|workload| workload.gcp.as_ref())
                .is_some_and(|config| {
                    populated(&[
                        &config.token_url,
                        &config.subject_token_file,
                        &config.audience,
                    ])
                }),
            "azure" => workload
                .and_then(|workload| workload.azure.as_ref())
                .is_some_and(|config| {
                    populated(&[
                        &config.token_url,
                        &config.subject_token_file,
                        &config.tenant_id,
                        &config.client_id,
                        &config.scope,
                    ])
                }),
            _ => false,
        }
    }

    /// Whether config selects the remote HTTP signer (ADR-0309).
    #[must_use]
    pub fn remote_is_requested(&self) -> bool {
        [self.backend.as_deref(), self.provider.as_deref()]
            .into_iter()
            .flatten()
            .any(|selection| selection.trim().eq_ignore_ascii_case("remote"))
    }

    /// Remote signer block when `backend`/`provider` = `remote`.
    ///
    /// Returns `Ok(None)` unless remote is explicitly requested — a bare `jwt.remote.url`
    /// without `backend`/`provider` = `remote` is ignored (not activated).
    ///
    /// # Errors
    ///
    /// Returns [`SecretError::InvalidFormat`] when remote is requested and `jwt.remote.url` is empty.
    pub fn remote_http_endpoint(&self) -> Result<Option<&RemoteSignerConfig>, SecretError> {
        if !self.remote_is_requested() {
            return Ok(None);
        }
        let selections: Vec<_> = [self.backend.as_deref(), self.provider.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|selection| !selection.is_empty())
            .collect();
        if selections
            .iter()
            .any(|selection| !selection.eq_ignore_ascii_case("remote"))
        {
            return Err(SecretError::InvalidFormat(
                "ambiguous remote signer selection".into(),
            ));
        }
        let url = self.remote.as_ref().map_or("", |r| r.url.trim());
        if url.is_empty() {
            return Err(SecretError::InvalidFormat(
                "remote signer url absent — fail-closed".to_string(),
            ));
        }
        Ok(self.remote.as_ref())
    }

    /// Effective JWKS URL: explicit `jwks_url` or derived from `public_base_url`.
    #[must_use]
    pub fn effective_jwks_url(&self) -> Option<String> {
        if let Some(url) = &self.jwks_url {
            if !url.trim().is_empty() {
                return Some(url.clone());
            }
        }
        let base = self.public_base_url.trim();
        if base.is_empty() {
            None
        } else {
            Some(format!(
                "{}/iam/.well-known/jwks.json",
                base.trim_end_matches('/')
            ))
        }
    }

    /// Resolve optional Transit URL + token from `[jwt].transit_*` or `secret = vault`.
    #[must_use]
    pub fn transit_endpoint(&self) -> Option<(String, String)> {
        if let (Some(url), Some(token)) = (&self.transit_url, &self.transit_token) {
            let url = url.trim();
            let token = token.trim();
            if !url.is_empty() && !token.is_empty() {
                return Some((url.to_string(), token.to_string()));
            }
        }
        if let SecretStorage::Vault { url, token, .. } = &self.secret {
            let url = url.trim();
            let token = token.trim();
            if !url.is_empty() && !token.is_empty() {
                return Some((url.to_string(), token.to_string()));
            }
        }
        None
    }
}

/// Validate a remote signing destination before resolving credentials or doing I/O.
///
/// # Errors
/// Returns an opaque [`SecretError::InvalidFormat`] for forbidden destinations or key IDs.
pub fn validate_remote_signer_endpoint(
    base: &str,
    key_id: &str,
    mode: SecurityMode,
) -> Result<url::Url, SecretError> {
    let invalid =
        || SecretError::InvalidFormat("invalid remote signer endpoint configuration".into());
    if base.trim() != base
        || base.chars().any(|c| c.is_control() || c == '\\')
        || key_id.trim().is_empty()
        || matches!(key_id, "." | "..")
    {
        return Err(invalid());
    }
    let url = url::Url::parse(base).map_err(|_| invalid())?;
    let authority = base
        .split_once("://")
        .ok_or_else(invalid)?
        .1
        .split(['/', '?', '#'])
        .next()
        .ok_or_else(invalid)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || authority.contains('@')
        || authority.ends_with(':')
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    if url.scheme() == "http" {
        let literal_loopback = authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:");
        if mode == SecurityMode::Verified || !literal_loopback {
            return Err(invalid());
        }
    }
    Ok(url)
}

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            secret: SecretStorage::PlainText {
                value: String::new(),
            },
            expiration_seconds: default_jwt_expiration(),
            issuer: default_jwt_issuer(),
            audience: default_jwt_audience(),
            public_base_url: default_public_base_url(),
            jwks_url: None,
            allowed_algorithms: Vec::new(),
            oauth_state_secret: default_oauth_state_secret(),
            transit_url: None,
            transit_token: None,
            workload: None,
            backend: None,
            provider: None,
            remote: None,
            platform_transit: None,
        }
    }
}

#[cfg(test)]
mod signing_security_tests {
    use super::*;

    fn remote_configuration(url: &str) -> JwtConfig {
        JwtConfig {
            backend: Some("remote".into()),
            allowed_algorithms: vec!["RS256".into()],
            remote: Some(RemoteSignerConfig {
                url: url.into(),
                key_id: "isolated-key".into(),
                token: Some("isolated-static-credential".into()),
            }),
            ..unreadable_pem()
        }
    }

    #[test]
    fn remote_endpoint_security_modes_are_explicit() {
        for mode in [
            SecurityMode::Verified,
            SecurityMode::LocalInsecure,
            SecurityMode::IsolatedTest,
        ] {
            let valid = remote_configuration("https://signer.example/prefix");
            assert!(valid.validate_signing_security(mode).is_ok());
            for local in ["http://127.0.0.1:1234/prefix", "http://[::1]:1234"] {
                assert_eq!(
                    remote_configuration(local)
                        .validate_signing_security(mode)
                        .is_ok(),
                    mode != SecurityMode::Verified
                );
            }
            for invalid in [
                "http://localhost:1234",
                "http://signer.example",
                "http://192.168.1.1",
                "relative",
                "ftp://signer.example",
                "https:///",
                "https://signer.example:65536",
                "https://user@signer.example",
                "https://@signer.example",
                "https://user:pass@signer.example",
                "https://signer.example?",
                "https://signer.example#",
                " https://signer.example",
                "https://signer.example ",
                "https://signer.example/\npath",
                "https://signer.example\\path",
            ] {
                assert!(
                    remote_configuration(invalid)
                        .validate_signing_security(mode)
                        .is_err(),
                    "invalid endpoint admitted in {mode:?}"
                );
            }
            for (backend, provider) in [
                ("remote", "transit"),
                ("transit", "remote"),
                ("pem", "remote"),
                ("remote", "pem"),
            ] {
                let mut ambiguous = valid.clone();
                ambiguous.backend = Some(backend.into());
                ambiguous.provider = Some(provider.into());
                assert!(ambiguous.validate_signing_security(mode).is_err());
                assert!(ambiguous.remote_http_endpoint().is_err());
            }
            let mut alias = valid.clone();
            alias.backend = None;
            alias.provider = Some(" remote ".into());
            assert!(alias.validate_signing_security(mode).is_ok());
            assert!(alias.remote_http_endpoint().unwrap().is_some());
            alias.backend = Some(" ".into());
            assert!(alias.remote_http_endpoint().unwrap().is_some());
            alias.provider = None;
            assert!(alias.remote_http_endpoint().unwrap().is_none());
            for key_id in ["", " ", ".", ".."] {
                let mut invalid = valid.clone();
                invalid.remote.as_mut().unwrap().key_id = key_id.into();
                assert!(invalid.validate_signing_security(mode).is_err());
            }
        }
    }

    #[test]
    fn remote_verified_requires_rs256_only() {
        for algorithms in [vec!["HS256"], vec!["PS256"], vec!["RS256", " HS256 "]] {
            let mut jwt = remote_configuration("https://signer.example");
            jwt.allowed_algorithms = algorithms.into_iter().map(str::to_owned).collect();
            assert!(jwt
                .validate_signing_security(SecurityMode::Verified)
                .is_err());
        }
        let jwt = remote_configuration("https://signer.example");
        assert!(jwt
            .validate_signing_security(SecurityMode::Verified)
            .is_ok());
        let mut implicit_rs256 = jwt;
        implicit_rs256.allowed_algorithms.clear();
        assert!(implicit_rs256
            .validate_signing_security(SecurityMode::Verified)
            .is_ok());
        // An absent allowlist already means RS256-only in the effective
        // verifier, without resolving the deliberately unreadable PEM.
        let verifier = implicit_rs256.http_verifier_auth().unwrap();
        assert_eq!(verifier.jwt.allowed_algorithms, vec!["RS256"]);
        assert!(verifier.jwt.hs256_secret.is_none());
        assert_eq!(
            verifier.jwt.issuer.as_deref(),
            Some(implicit_rs256.platform_issuer().as_str())
        );
    }

    fn unreadable_pem() -> JwtConfig {
        JwtConfig {
            secret: SecretStorage::PemFile {
                private_key_path: "must-not-read/private.pem".into(),
                public_key_path: "must-not-read/public.pem".into(),
                key_id: Some("must-not-use-bootstrap".into()),
            },
            ..JwtConfig::default()
        }
    }

    #[test]
    fn verified_private_pem_is_rejected_before_secret_resolution() {
        let jwt = unreadable_pem();
        let error = jwt
            .validate_signing_security(SecurityMode::Verified)
            .unwrap_err();
        assert!(error.to_string().contains("private PEM provider forbidden"));
        assert!(jwt
            .validate_signing_security(SecurityMode::LocalInsecure)
            .is_ok());
        assert!(jwt
            .validate_signing_security(SecurityMode::IsolatedTest)
            .is_ok());
    }

    #[test]
    fn verified_transit_requires_explicit_positive_binding_and_does_not_resolve_private_pem() {
        let mut jwt = unreadable_pem();
        jwt.backend = Some("transit".into());
        jwt.transit_url = Some("https://bao.example".into());
        jwt.transit_token = Some("fixture-token".into());
        assert!(jwt
            .validate_signing_security(SecurityMode::Verified)
            .is_err());
        jwt.platform_transit = Some(PlatformTransitConfig {
            provider_key_ref: "platform-fixture".into(),
            provider_key_version: 7,
            credential_ref: "platform-credential".into(),
        });
        assert!(jwt
            .validate_signing_security(SecurityMode::Verified)
            .is_ok());
        assert!(jwt.uses_rsa());
        let auth = jwt.http_verifier_auth().unwrap();
        assert_eq!(
            auth.jwt.issuer.as_deref(),
            Some(jwt.platform_issuer().as_str())
        );
        assert!(auth.jwt.hs256_secret.is_none());
        jwt.platform_transit.as_mut().unwrap().provider_key_version = 0;
        assert!(jwt
            .validate_signing_security(SecurityMode::Verified)
            .is_err());
        jwt.platform_transit.as_mut().unwrap().provider_key_version = 7;
        jwt.transit_url = Some("http://bao.example".into());
        assert!(jwt
            .validate_signing_security(SecurityMode::Verified)
            .is_err());
        assert!(jwt
            .validate_signing_security(SecurityMode::IsolatedTest)
            .is_ok());
        jwt.public_base_url.clear();
        jwt.jwks_url = None;
        assert!(jwt
            .http_verifier_auth()
            .unwrap_err()
            .to_string()
            .contains("JWKS authority URL"));
    }
}

/// JWT algorithm configuration
/// This is re-exported from the infra crate to avoid circular dependencies
/// It should match the `JwtAlgorithm` enum in `infra::token::jwt_encoder`
#[derive(Debug, Clone)]
pub enum JwtAlgorithm {
    /// RSA256 with key pair
    RS256(JwtKeyPair),
    /// HMAC256 with secret
    HS256(String),
}

/// JWT key pair for token signing and verification
/// This is re-exported from the domain to avoid circular dependencies
#[derive(Debug, Clone)]
pub struct JwtKeyPair {
    /// Private key (RS256)
    pub private_key: String,
    /// Public key (RS256)
    pub public_key: String,
    /// Key ID
    pub kid: String,
}

/// Deployment opt-in for delivery of profile address verification links.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProfileEmailVerificationConfig {
    /// Trusted public HTTPS landing URL; no URL is assumed when unset.
    pub landing_url: Option<String>,
}

/// Main application configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Explicit boot-time security and authentication abuse policy.
    #[serde(default)]
    pub security: SecurityConfig,
    /// Required before serving passwords. The issuer, session and data keys
    /// are independent of this profile.
    #[serde(default)]
    pub password_verifier: password::PasswordVerifier,
    /// Mounted file containing exactly 32 raw bytes dedicated to TOTP encryption.
    #[serde(default)]
    pub totp_key_file: Option<std::path::PathBuf>,
    /// Server configuration
    pub server: ServerConfig,
    /// Shared authentication verifier configuration
    #[serde(default)]
    pub auth: AuthConfig,
    /// Database configuration
    pub database: DatabaseConfig,
    /// Federated `IdP` connector registry (`[[idp.connectors]]`)
    #[serde(default)]
    pub idp: IdpConfig,
    /// No organization connection is selectable without explicit operator slots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_connections: Vec<WorkConnectionConfig>,
    /// Exact authenticated Hive client certificate DNS SAN for the private RPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_administration_hive_san: Option<String>,
    /// Dedicated mTLS peer for the exact-address ownership check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_address_hive_san: Option<String>,
    /// Unpadded base64url X25519 public key. No receiver secret on IAM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_public_key: Option<String>,
    /// Disabled until every serving S01 writer supports the enrollment fence.
    #[serde(default)]
    pub directory_enrollment: directory_enrollment::DirectoryEnrollmentConfig,
    /// JWT configuration
    pub jwt: JwtConfig,
    /// Logging configuration
    pub logging: LoggingConfig,
    /// Scaleway configuration
    #[serde(default)]
    pub scaleway: ScalewayConfig,
    /// Command configuration
    #[serde(default)]
    pub command: CommandConfig,
    /// Saved address ownership proof, independent of signup and login.
    #[serde(default)]
    pub profile_email_verification: ProfileEmailVerificationConfig,
    /// Queue configuration (Kafka, SQS, or Disabled)
    pub queue: QueueConfig,
    /// Legacy Kafka configuration (for backward compatibility)
    #[serde(default)]
    pub kafka: KafkaConfig,
    /// Shared secret for internal `IdP` token routes
    #[serde(default)]
    pub internal_service_token: String,
    /// Environment variable holding the dedicated admission checkpoint capability.
    #[serde(default)]
    pub session_checkpoint_token_env: Option<String>,
    /// Reserved session fallback is unmounted unless explicitly configured.
    #[serde(default)]
    pub session_fallback: Option<SessionFallbackConfig>,
    /// Replicated browser account admission is disabled unless explicitly enabled.
    #[serde(default)]
    pub browser: BrowserSessionConfig,
    /// Mounted file holding the dedicated reset delivery capability.
    #[serde(default)]
    pub reset_delivery_token_file: Option<std::path::PathBuf>,
    /// Account suspension, pending deletion, and definitive erasure settings (ADR 0425).
    #[serde(default)]
    pub account_lifecycle: account_lifecycle::AccountLifecycleConfig,
}

/// Explicit, deployment-qualified limits for the reserved IAM lane.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFallbackConfig {
    /// Optional legacy token env var name (ignored/omitted under mTLS-only admission).
    #[serde(default)]
    pub token_env: Option<String>,
    pub max_connections: u32,
    pub concurrency: usize,
    pub spacing_ms: u64,
    pub response_ms: u64,
    pub response_margin_ms: u64,
    pub checkout_ms: u64,
    pub statement_ms: u64,
    pub cleanup_ms: u64,
}

// Default value functions
impl AppConfig {
    /// Validate explicit HTTP authorization provenance against the signing authority.
    ///
    /// # Errors
    ///
    /// Returns an opaque configuration error for absent, invalid or inconsistent policy.
    /// This check never resolves secrets or contacts a signing provider.
    pub fn validate_principal_policy(&self) -> Result<(), SecretError> {
        let (Some(issuer), Some(historical)) = (
            self.auth.jwt.platform_issuer.as_ref(),
            self.auth.jwt.allow_historical_platform_issuer,
        ) else {
            return Err(SecretError::InvalidFormat(
                "PRINCIPAL_POLICY_UNAVAILABLE".into(),
            ));
        };
        rustycog::permission::PrincipalPolicy::new(issuer.clone(), historical)
            .map_err(|_| SecretError::InvalidFormat("PRINCIPAL_INVALID".into()))?;
        if issuer != &self.jwt.platform_issuer() {
            return Err(SecretError::InvalidFormat(
                "PRINCIPAL_INVALID: policy does not match signing authority".into(),
            ));
        }
        Ok(())
    }

    /// Build the HTTP verifier with explicit deployment policy and mesh settings.
    ///
    /// # Errors
    ///
    /// Returns an error before secret resolution if policy is missing or inconsistent,
    /// or forwards the existing cryptographic verifier configuration error.
    pub fn http_verifier_auth(&self) -> Result<AuthConfig, SecretError> {
        self.validate_principal_policy()?;
        let mut auth = self.jwt.http_verifier_auth()?;
        auth.jwt
            .platform_issuer
            .clone_from(&self.auth.jwt.platform_issuer);
        auth.jwt.allow_historical_platform_issuer = self.auth.jwt.allow_historical_platform_issuer;
        auth.mesh = self.auth.mesh.clone();
        Ok(auth)
    }
}

const fn default_jwt_expiration() -> u64 {
    900 // 15 minutes
}

fn default_jwt_issuer() -> String {
    "iamrusty".to_string()
}

fn default_jwt_audience() -> String {
    "aiforall".to_string()
}

const fn default_oauth_state_secret() -> String {
    String::new()
}

fn default_public_base_url() -> String {
    "http://127.0.0.1:8080".to_string()
}

/// Global configuration cache
static CONFIG_CACHE: OnceLock<Arc<Mutex<Option<AppConfig>>>> = OnceLock::new();

/// Configuration cache implementation for `AppConfig`
pub struct AppConfigCache;

impl ConfigCache<AppConfig> for AppConfigCache {
    fn get_cached() -> Option<AppConfig> {
        let cache = CONFIG_CACHE.get_or_init(|| Arc::new(Mutex::new(None)));
        cache.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_cached(config: AppConfig) {
        let cache = CONFIG_CACHE.get_or_init(|| Arc::new(Mutex::new(None)));
        *cache.lock().unwrap_or_else(PoisonError::into_inner) = Some(config);
    }

    fn clear_cached() {
        let cache = CONFIG_CACHE.get_or_init(|| Arc::new(Mutex::new(None)));
        *cache.lock().unwrap_or_else(PoisonError::into_inner) = None;
        debug!("AppConfig cache cleared");
    }
}

/// Configuration loader implementation for `AppConfig`
impl ConfigLoader<Self> for AppConfig {
    fn create_default() -> Self {
        Self {
            server: ServerConfig::default(),
            auth: AuthConfig::default(),
            security: SecurityConfig::default(),
            password_verifier: password::PasswordVerifier::default(),
            totp_key_file: None,
            database: DatabaseConfig::default(),
            idp: IdpConfig::default(),
            work_connections: Vec::new(),
            work_administration_hive_san: None,
            verified_address_hive_san: None,
            delivery_public_key: None,
            directory_enrollment: directory_enrollment::DirectoryEnrollmentConfig::default(),
            jwt: JwtConfig {
                secret: SecretStorage::PlainText {
                    value: "your-256-bit-secret-key-change-this-in-production".to_string(),
                },
                expiration_seconds: default_jwt_expiration(),
                issuer: default_jwt_issuer(),
                audience: default_jwt_audience(),
                public_base_url: default_public_base_url(),
                jwks_url: None,
                allowed_algorithms: vec!["RS256".to_string()],
                oauth_state_secret: default_oauth_state_secret(),
                transit_url: None,
                transit_token: None,
                workload: None,
                backend: None,
                provider: None,
                remote: None,
                platform_transit: None,
            },
            logging: LoggingConfig::default(),
            scaleway: ScalewayConfig::default(),
            command: CommandConfig::default(),
            queue: QueueConfig::default(),
            kafka: KafkaConfig::default(),
            internal_service_token: String::new(),
            session_checkpoint_token_env: None,
            session_fallback: None,
            browser: BrowserSessionConfig::default(),
            reset_delivery_token_file: None,
            profile_email_verification: ProfileEmailVerificationConfig::default(),
            account_lifecycle: account_lifecycle::AccountLifecycleConfig::default(),
        }
    }

    fn config_prefix() -> &'static str {
        "IAM"
    }
}

impl HasDbConfig for AppConfig {
    fn db_config(&self) -> &DatabaseConfig {
        &self.database
    }

    fn set_db_config(&mut self, config: DatabaseConfig) {
        self.database = config;
    }
}

impl HasQueueConfig for AppConfig {
    fn queue_config(&self) -> &QueueConfig {
        &self.queue
    }

    fn set_queue_config(&mut self, config: QueueConfig) {
        self.queue = config;
    }
}

impl HasServerConfig for AppConfig {
    fn server_config(&self) -> &ServerConfig {
        &self.server
    }

    fn set_server_config(&mut self, config: ServerConfig) {
        self.server = config;
    }
}

impl HasLoggingConfig for AppConfig {
    fn logging_config(&self) -> &LoggingConfig {
        &self.logging
    }

    fn set_logging_config(&mut self, config: LoggingConfig) {
        self.logging = config;
    }
}

impl HasScalewayConfig for AppConfig {
    fn scaleway_config(&self) -> &ScalewayConfig {
        &self.scaleway
    }

    fn set_scaleway_config(&mut self, config: ScalewayConfig) {
        self.scaleway = config;
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self::create_default()
    }
}

/// Load configuration from environment and config files
/// This function caches the configuration to ensure consistent behavior,
/// especially for random port generation in database configuration.
///
/// # Errors
///
/// Returns [`ConfigError`] if configuration files or environment cannot be loaded.
pub fn load_config() -> Result<AppConfig, ConfigError> {
    load_config_with_cache::<AppConfig, AppConfigCache>()
}

/// Clear the configuration cache
pub fn clear_config_cache() {
    AppConfigCache::clear_cached();
}

/// Generate a default configuration file in TOML format
///
/// # Errors
///
/// Returns [`ConfigError`] if the default configuration cannot be serialized to TOML.
pub fn generate_default_config() -> Result<String, ConfigError> {
    generate_default_config_toml::<AppConfig>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iam_http_policy_is_explicit_and_checked_before_secret_resolution() {
        let mut config = AppConfig::default();
        config.jwt.secret = SecretStorage::PemFile {
            private_key_path: "must-not-read/private.pem".into(),
            public_key_path: "must-not-read/public.pem".into(),
            key_id: None,
        };
        for (issuer, historical, code) in [
            (None, None, "PRINCIPAL_POLICY_UNAVAILABLE"),
            (
                Some(config.jwt.platform_issuer()),
                None,
                "PRINCIPAL_POLICY_UNAVAILABLE",
            ),
            (None, Some(false), "PRINCIPAL_POLICY_UNAVAILABLE"),
            (Some(String::new()), Some(false), "PRINCIPAL_INVALID"),
            (
                Some(" https://platform.example/iam".into()),
                Some(false),
                "PRINCIPAL_INVALID",
            ),
            (Some("x".repeat(257)), Some(false), "PRINCIPAL_INVALID"),
            (
                Some("https://foreign.example/iam".into()),
                Some(false),
                "PRINCIPAL_INVALID",
            ),
        ] {
            config.auth.jwt.platform_issuer = issuer;
            config.auth.jwt.allow_historical_platform_issuer = historical;
            assert!(config
                .http_verifier_auth()
                .unwrap_err()
                .to_string()
                .contains(code));
        }
        config.auth.jwt.platform_issuer = Some(config.jwt.platform_issuer());
        config.auth.jwt.allow_historical_platform_issuer = Some(false);
        let auth = config
            .http_verifier_auth()
            .expect("RS256 verifier never resolves PEM");
        assert_eq!(auth.jwt.platform_issuer, config.auth.jwt.platform_issuer);
        assert_eq!(auth.jwt.allow_historical_platform_issuer, Some(false));
        let pure = config
            .jwt
            .http_verifier_auth()
            .expect("pure crypto helper remains available");
        assert!(pure.jwt.platform_issuer.is_none());
        assert!(pure.jwt.allow_historical_platform_issuer.is_none());
    }

    #[test]
    fn test_app_config_default() {
        let config = AppConfig::default();
        assert_eq!(config.server.host, "localhost");
        assert_eq!(config.server.port, 8080);
        assert_eq!(config.database.host, "localhost");
        assert_eq!(config.database.port, 0);
        assert_eq!(config.jwt.expiration_seconds, 900);
    }

    #[test]
    fn test_config_cache() {
        // Clear any existing cache
        AppConfigCache::clear_cached();

        // Should return None initially
        assert!(AppConfigCache::get_cached().is_none());

        // Set a config
        let config = AppConfig::default();
        AppConfigCache::set_cached(config.clone());

        // Should return the cached config
        let cached = AppConfigCache::get_cached().unwrap();
        assert_eq!(cached.server.host, config.server.host);

        // Clear cache
        AppConfigCache::clear_cached();
        assert!(AppConfigCache::get_cached().is_none());
    }

    #[test]
    fn test_generate_default_config() {
        let toml_config = generate_default_config().expect("Should generate default config");
        assert!(toml_config.contains("[server]"));
        assert!(toml_config.contains("[database]"));
        assert!(toml_config.contains("[idp]"));
        assert!(toml_config.contains("[jwt]"));
    }

    #[test]
    fn http_verifier_auth_copies_hmac_issuer_secret() {
        let jwt = JwtConfig {
            secret: SecretStorage::PlainText {
                value: "rustycog-dev-hs256-secret".to_string(),
            },
            public_base_url: String::new(),
            jwks_url: None,
            ..JwtConfig::default()
        };

        let auth = jwt
            .http_verifier_auth()
            .expect("HMAC issuer must map to AuthConfig");
        assert_eq!(
            auth.jwt.hs256_secret.as_deref(),
            Some("rustycog-dev-hs256-secret")
        );
    }

    #[test]
    fn http_verifier_auth_accepts_rsa_issuer() {
        let jwt = JwtConfig {
            secret: SecretStorage::PemFile {
                private_key_path: "unused-private.pem".to_string(),
                public_key_path: "unused-public.pem".to_string(),
                key_id: Some("kid".to_string()),
            },
            public_base_url: "http://127.0.0.1:8080".to_string(),
            jwks_url: Some("http://127.0.0.1:8080/iam/.well-known/jwks.json".to_string()),
            allowed_algorithms: vec!["RS256".to_string()],
            ..JwtConfig::default()
        };

        let auth = jwt
            .http_verifier_auth()
            .expect("RSA issuer must map to JWKS AuthConfig");
        assert_eq!(
            auth.jwt.jwks_url.as_deref(),
            Some("http://127.0.0.1:8080/iam/.well-known/jwks.json")
        );
        assert_eq!(auth.jwt.allowed_algorithms, vec!["RS256".to_string()]);
        assert_eq!(
            auth.jwt.issuer.as_deref(),
            Some("http://127.0.0.1:8080/iam")
        );
        assert!(auth.jwt.hs256_secret.is_none());
    }

    #[test]
    fn http_verifier_auth_rs256_only_excludes_hs256() {
        let jwt = JwtConfig {
            secret: SecretStorage::PemFile {
                private_key_path: "unused-private.pem".to_string(),
                public_key_path: "unused-public.pem".to_string(),
                key_id: Some("kid".to_string()),
            },
            public_base_url: "http://127.0.0.1:8080".to_string(),
            jwks_url: Some("http://127.0.0.1:8080/iam/.well-known/jwks.json".to_string()),
            allowed_algorithms: vec!["RS256".to_string()],
            ..JwtConfig::default()
        };
        let auth = jwt.http_verifier_auth().expect("RS256 config");
        assert_eq!(auth.jwt.allowed_algorithms, vec!["RS256".to_string()]);
        assert!(!auth.jwt.allowed_algorithms.iter().any(|a| a == "HS256"));
        assert!(auth.jwt.hs256_secret.is_none());
    }

    #[test]
    fn http_verifier_auth_mixed_window_keeps_independent_hmac_issuer() {
        let jwt = JwtConfig {
            secret: SecretStorage::PlainText {
                value: "explicit-legacy-hmac-secret".into(),
            },
            issuer: "legacy-hmac-issuer".into(),
            public_base_url: "https://platform.example".into(),
            allowed_algorithms: vec!["RS256".into(), "HS256".into()],
            ..JwtConfig::default()
        };
        let auth = jwt
            .http_verifier_auth()
            .expect("retain explicit HS256 config");
        assert_eq!(auth.jwt.issuer.as_deref(), Some("legacy-hmac-issuer"));
        assert_ne!(
            auth.jwt.issuer.as_deref(),
            Some(jwt.platform_issuer().as_str())
        );
        assert_eq!(
            auth.jwt.hs256_secret.as_deref(),
            Some("explicit-legacy-hmac-secret")
        );
        assert_eq!(auth.jwt.allowed_algorithms, vec!["RS256", "HS256"]);
    }
}
