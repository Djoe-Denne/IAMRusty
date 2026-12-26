//! Typed configuration for Lazaret.

use lazaret_domain::{DEFAULT_CERT_TTL_HOURS, DEFAULT_SESSION_TTL_MINUTES};
use rustycog::config::{
    AuthConfig, HasDbConfig, HasLoggingConfig, HasQueueConfig, HasServerConfig,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub use rustycog::config::{
    load_config_fresh, CommandConfig, ConfigError, ConfigLoader, DatabaseConfig, LoggingConfig,
    QueueConfig, ServerConfig,
};

pub use rustycog::logger::setup_logging;

/// Dedicated workload-identity settings. Distinct from [`AuthConfig`] / `[auth.jwt]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentityConfig {
    /// Session token TTL in minutes (implementation default [`DEFAULT_SESSION_TTL_MINUTES`]).
    #[serde(default = "default_session_ttl_minutes")]
    pub session_ttl_minutes: u64,
    /// Client certificate TTL in hours (implementation default [`DEFAULT_CERT_TTL_HOURS`]).
    #[serde(default = "default_cert_ttl_hours")]
    pub cert_ttl_hours: u64,
    /// Optional dedicated Ed25519 PKCS#8 PEM. Empty/dev → ephemeral key at boot.
    #[serde(default)]
    pub session_signing_key_pem: Option<String>,
    /// Platform CA certificate PEM path. Empty/whitespace → ephemeral in-process CA.
    #[serde(default)]
    pub ca_cert_pem_path: String,
    /// Platform CA private-key PEM path. Empty/whitespace → ephemeral in-process CA.
    #[serde(default)]
    pub ca_key_pem_path: String,
}

impl Default for IdentityConfig {
    fn default() -> Self {
        Self {
            session_ttl_minutes: default_session_ttl_minutes(),
            cert_ttl_hours: default_cert_ttl_hours(),
            session_signing_key_pem: None,
            ca_cert_pem_path: String::new(),
            ca_key_pem_path: String::new(),
        }
    }
}

const fn default_session_ttl_minutes() -> u64 {
    DEFAULT_SESSION_TTL_MINUTES
}

const fn default_cert_ttl_hours() -> u64 {
    DEFAULT_CERT_TTL_HOURS
}

/// Manifesto live consult (binding / consents / grants). Distinct from `[auth.jwt]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestoServiceConfig {
    /// Manifesto HTTP prefix (`http://manifesto-service:8080/manifesto` in development).
    #[serde(default = "default_manifesto_base_url")]
    pub base_url: String,
    /// HTTP timeout in seconds.
    #[serde(default = "default_manifesto_timeout_seconds")]
    pub timeout_seconds: u64,
    /// Pre-signed Bearer override. Non-empty skips HS256 signing.
    #[serde(default)]
    pub bearer_token: String,
    /// HS256 secret used to sign the snapshot GET when `bearer_token` is empty.
    #[serde(default)]
    pub hs256_secret: Option<String>,
    /// Snapshot JWT `iss` claim.
    #[serde(default = "default_grant_snapshot_issuer")]
    pub issuer: String,
    /// Snapshot JWT `aud` claim.
    #[serde(default = "default_grant_snapshot_audience")]
    pub audience: String,
}

impl Default for ManifestoServiceConfig {
    fn default() -> Self {
        Self {
            base_url: default_manifesto_base_url(),
            timeout_seconds: default_manifesto_timeout_seconds(),
            bearer_token: String::new(),
            hs256_secret: None,
            issuer: default_grant_snapshot_issuer(),
            audience: default_grant_snapshot_audience(),
        }
    }
}

fn default_manifesto_base_url() -> String {
    "http://127.0.0.1:8080/manifesto".to_owned()
}

const fn default_manifesto_timeout_seconds() -> u64 {
    10
}

fn default_grant_snapshot_issuer() -> String {
    "aiforall-platform".to_owned()
}

fn default_grant_snapshot_audience() -> String {
    "manifesto-bindings".to_owned()
}

/// Which KV adapter is active (`postgres` or `redis`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KvConfig {
    /// Adapter name.
    #[serde(default = "default_kv_backend")]
    pub backend: String,
}

impl Default for KvConfig {
    fn default() -> Self {
        Self {
            backend: default_kv_backend(),
        }
    }
}

fn default_kv_backend() -> String {
    "postgres".to_owned()
}

/// Redis connection (used when [`KvConfig::backend`] is `redis`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisConfig {
    /// Redis hostname.
    #[serde(default = "default_redis_hostname")]
    pub hostname: String,
    /// TCP port (`0` unused in tests; the fixture supplies the mapped port).
    #[serde(default = "default_redis_port")]
    pub port: u16,
    /// Enable verified native Redis TLS (legacy configurations default to false).
    #[serde(default)]
    pub tls_enabled: bool,
    /// Explicit PEM trust anchors; required exactly when TLS is enabled.
    #[serde(default)]
    pub tls_ca_cert_path: Option<PathBuf>,
    /// Optional Redis 7 ACL username (e.g., `svc_lazaret`).
    #[serde(default)]
    pub username: Option<String>,
    /// Optional file containing the Redis ACL password (required in hardened runtime).
    #[serde(default)]
    pub password_file: Option<PathBuf>,
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            hostname: default_redis_hostname(),
            port: default_redis_port(),
            tls_enabled: false,
            tls_ca_cert_path: None,
            username: None,
            password_file: None,
        }
    }
}

fn default_redis_hostname() -> String {
    "127.0.0.1".to_owned()
}

const fn default_redis_port() -> u16 {
    6379
}

impl RedisConfig {
    /// Validated `redis://hostname:port` or `rediss://hostname:port`.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid hostname or inconsistent TLS/CA settings.
    pub fn url(&self) -> Result<String, ConfigError> {
        match (self.tls_enabled, self.tls_ca_cert_path.as_deref()) {
            (true, None) => {
                return Err(ConfigError::Message("Redis TLS requires a CA path".into()));
            }
            (false, Some(_)) => {
                return Err(ConfigError::Message("Redis CA requires TLS".into()));
            }
            (true, Some(path)) if path.as_os_str().is_empty() => {
                return Err(ConfigError::Message("Redis TLS requires a CA path".into()));
            }
            _ => {}
        }
        let host = url::Host::parse(&self.hostname)
            .map_err(|_| ConfigError::Message("Invalid Redis hostname".into()))?;
        let scheme = if self.tls_enabled { "rediss" } else { "redis" };
        Ok(format!("{scheme}://{host}:{}", self.port))
    }

    /// Read the configured Redis ACL password from [`Self::password_file`], if any.
    ///
    /// # Errors
    ///
    /// Returns an error if `password_file` is set but unreadable or empty.
    pub fn read_password(&self) -> Result<Option<String>, ConfigError> {
        let Some(path) = self.password_file.as_deref() else {
            return Ok(None);
        };
        let raw = std::fs::read_to_string(path)
            .map_err(|_| ConfigError::Message("Failed to read Redis ACL password file".into()))?;
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Err(ConfigError::Message(
                "Redis ACL password file must not be empty".into(),
            ));
        }
        Ok(Some(trimmed.to_owned()))
    }
}

/// OpenBao/Vault HTTP KV API.
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct VaultConfig {
    /// Base URL (`https://openbao.aiforall-secrets.svc.cluster.local:8443`).
    #[serde(default)]
    pub base_url: String,
    /// Token header (local/test fallback; production deployments use `token_file`).
    #[serde(default, skip_serializing)]
    pub token: String,
    /// Path to a rotated `OpenBao` agent-sink token file (preferred over inline `token`).
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// KV mount (`secret`).
    #[serde(default = "default_vault_mount")]
    pub mount: String,
    /// Optional PEM CA bundle for verified HTTPS; never disables hostname checks.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
}

impl std::fmt::Debug for VaultConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultConfig")
            .field("base_url", &self.base_url)
            .field("token", &"[REDACTED]")
            .field("token_file", &self.token_file)
            .field("mount", &self.mount)
            .field("ca_cert_path", &self.ca_cert_path)
            .finish()
    }
}

fn default_vault_mount() -> String {
    "secret".to_owned()
}

/// Operator-admitted named connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorEntry {
    /// Plugin-visible name.
    pub name: String,
    /// Admitted base URL.
    pub url: String,
    /// Optional operator-admitted `OpenBao` secret paths/prefixes (segment-matched).
    /// When empty, only connector-scoped binding secrets (`bindings/{binding_id}/connectors/{name}/...`) are allowed.
    #[serde(default)]
    pub allowed_secret_prefixes: Vec<String>,
}

/// Main application configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    /// Opt-in runtime transport. Negative legacy fences remain enforced even
    /// when this feature is disabled; disabling is never a rollback to legacy.
    #[serde(default)]
    pub runtime: RuntimeConfig,
    /// HTTP server bind.
    pub server: ServerConfig,
    /// JWT consumer (`hs256_secret`, issuer, audience) for rustycog `UserIdExtractor` only.
    #[serde(default)]
    pub auth: AuthConfig,
    /// Workload identity (dedicated session key, TTLs). Distinct from `[auth.jwt]`.
    #[serde(default)]
    pub identity: IdentityConfig,
    /// Manifesto live consult for binding grant snapshots.
    #[serde(default)]
    pub manifesto_service: ManifestoServiceConfig,
    /// Database configuration.
    pub database: DatabaseConfig,
    /// Logging configuration.
    pub logging: LoggingConfig,
    /// Command retry configuration.
    #[serde(default)]
    pub command: CommandConfig,
    /// Queue configuration (disabled this slice).
    pub queue: QueueConfig,
    /// Active KV adapter.
    #[serde(default)]
    pub kv: KvConfig,
    /// Redis (when `kv.backend = redis`).
    #[serde(default)]
    pub redis: RedisConfig,
    /// Vault/OpenBao HTTP.
    #[serde(default)]
    pub vault: VaultConfig,
    /// Operator-admitted named connectors.
    #[serde(default)]
    pub connectors: Vec<ConnectorEntry>,
    /// Optional isolated-plugin HTTP hop. Empty `endpoint_url` → in-process dispatch.
    #[serde(default)]
    pub plugin_hop: PluginHopConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Trusted platform URL including the Manifesto prefix, HTTPS only.
    #[serde(default)]
    pub manifesto_base_url: String,
    /// Platform mTLS client leaf/key PEM path (never sent to a plugin).
    #[serde(default)]
    pub client_identity_pem_path: String,
    /// Explicit platform server CA PEM path; no caller-selected discovery.
    #[serde(default)]
    pub server_ca_pem_path: String,
}

/// Locator config for the Lazaret → plugin HTTP hop (M5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginHopConfig {
    /// Plugin base URL (`http://host:port`). Empty disables the hop.
    /// Dette : `StaticPluginLocator`. Le gold path Kind utilise `use_dns_formula`.
    #[serde(default)]
    pub endpoint_url: String,
    /// Formule DNS Kind `plugin-{32hex}.apparatus-plugins.svc:8080` (ADR-0605).
    #[serde(default)]
    pub use_dns_formula: bool,
    /// Plugin service namespace for digest DNS routing; never trimmed or defaulted when explicit.
    #[serde(default = "default_plugin_namespace")]
    pub namespace: String,
}

fn default_plugin_namespace() -> String {
    "apparatus-plugins".to_owned()
}

impl Default for PluginHopConfig {
    fn default() -> Self {
        Self {
            endpoint_url: String::new(),
            use_dns_formula: false,
            namespace: default_plugin_namespace(),
        }
    }
}

impl PluginHopConfig {
    /// Validate DNS routing configuration without normalizing explicit input.
    ///
    /// # Errors
    /// Returns an error when DNS routing uses a namespace that is not a DNS-1123 label.
    pub fn validate(&self) -> Result<(), &'static str> {
        let bytes = self.namespace.as_bytes();
        let alnum = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        if self.use_dns_formula
            && !(bytes.len() <= 63
                && bytes.first().is_some_and(alnum)
                && bytes.last().is_some_and(alnum)
                && bytes.iter().all(|b| alnum(b) || *b == b'-'))
        {
            return Err("plugin namespace must be a nonempty DNS-1123 label of at most 63 bytes");
        }
        Ok(())
    }
}

/// Fail-closed runtime policy checks executed at Lazaret startup outside dev/test/local.
impl AppConfig {
    /// Validate security-critical configuration for the active `RUN_ENV`.
    ///
    /// # Errors
    /// Refuses committed dev HS256 secrets, oversized certificate TTLs, empty Vault
    /// tokens when Vault is enabled, or plaintext Redis backends in hardened runtimes.
    pub fn validate_for_env(&self, run_env: Option<&str>) -> Result<(), &'static str> {
        if !is_hardened_runtime(run_env) {
            return Ok(());
        }
        if self.identity.cert_ttl_hours == 0
            || self.identity.cert_ttl_hours > lazaret_domain::HARDENED_MAX_CERT_TTL_HOURS
        {
            return Err("Lazaret cert_ttl_hours must be 1 in hardened runtimes");
        }
        if self.manifesto_service.bearer_token.trim().is_empty() {
            let secret = self
                .manifesto_service
                .hs256_secret
                .as_deref()
                .unwrap_or_default()
                .trim();
            let lower = secret.to_ascii_lowercase();
            let bad = secret.len() < 32
                || matches!(
                    secret,
                    "manifesto-grant-snapshot-dev-hs256" | "manifesto-grant-snapshot-test-hs256"
                )
                || ["change-me", "changeme", "placeholder"]
                    .iter()
                    .any(|marker| lower.contains(marker));
            if bad {
                return Err(
                    "Lazaret requires a provisioned non-dev HS256 secret (>= 32 bytes) or bearer_token in hardened runtimes",
                );
            }
        }
        if !self.vault.base_url.trim().is_empty() {
            let has_token_file = self
                .vault
                .token_file
                .as_deref()
                .is_some_and(|p| !p.as_os_str().is_empty());
            let token = self.vault.token.trim();
            let lower = token.to_ascii_lowercase();
            let is_placeholder = ["change-me", "changeme", "placeholder"]
                .iter()
                .any(|m| lower.contains(m));
            if is_placeholder || (token.is_empty() && !has_token_file) {
                return Err(
                    "Lazaret Vault resolver requires vault.token_file or a non-placeholder token in hardened runtimes",
                );
            }
        }
        if self.kv.backend.eq_ignore_ascii_case("redis")
            && self
                .redis
                .tls_ca_cert_path
                .as_deref()
                .is_none_or(|p| p.as_os_str().is_empty())
        {
            return Err("Lazaret Redis KV requires tls_ca_cert_path in hardened runtimes");
        }
        Ok(())
    }
}

use security_invariants::is_hardened_runtime;

#[cfg(test)]
mod plugin_namespace_tests {
    use super::{AppConfig, PluginHopConfig};

    #[test]
    fn hardened_startup_rejects_dev_secret_oversized_ttl_empty_vault_token_and_plain_redis() {
        let mut cfg = AppConfig::default();
        assert!(cfg.validate_for_env(Some("test")).is_ok());
        assert!(cfg.validate_for_env(Some("production")).is_err());

        cfg.identity.cert_ttl_hours = 1;
        cfg.manifesto_service.hs256_secret = Some("manifesto-grant-snapshot-dev-hs256".into());
        assert!(cfg.validate_for_env(Some("production")).is_err());

        cfg.manifesto_service.hs256_secret =
            Some("9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into());
        assert!(cfg.validate_for_env(Some("production")).is_ok());
        assert!(cfg.validate_for_env(None).is_ok());

        cfg.identity.cert_ttl_hours = 24;
        assert!(cfg.validate_for_env(Some("production")).is_err());
        cfg.identity.cert_ttl_hours = 1;

        cfg.vault.base_url = "https://openbao.internal:8200".into();
        cfg.vault.token = "change-me-token".into();
        assert!(cfg.validate_for_env(Some("production")).is_err());
        cfg.vault.token.clear();
        cfg.vault.token_file = Some(std::path::PathBuf::from("/run/openbao/token"));
        assert!(cfg.validate_for_env(Some("production")).is_ok());
        cfg.vault.token_file = None;
        assert!(cfg.validate_for_env(Some("production")).is_err());
        cfg.vault.token = "s.realprovisionedtokenvalue".into();
        assert!(cfg.validate_for_env(Some("production")).is_ok());

        cfg.kv.backend = "redis".into();
        cfg.redis.tls_ca_cert_path = None;
        assert!(cfg.validate_for_env(Some("production")).is_err());
    }

    #[test]
    fn namespace_validation_is_strict_only_for_dns_routing() {
        assert_eq!(PluginHopConfig::default().namespace, "apparatus-plugins");
        for namespace in [
            "", "Mixed", "a.b", "ns/path", "ns:8080", "-ns", "ns-", " ns ",
        ] {
            let mut cfg = PluginHopConfig {
                namespace: namespace.to_owned(),
                use_dns_formula: true,
                ..PluginHopConfig::default()
            };
            assert!(cfg.validate().is_err(), "{namespace:?}");
            cfg.use_dns_formula = false;
            assert!(cfg.validate().is_ok());
        }
        for length in [1, 63, 64] {
            let cfg = PluginHopConfig {
                namespace: "a".repeat(length),
                use_dns_formula: true,
                ..PluginHopConfig::default()
            };
            assert_eq!(cfg.validate().is_ok(), length <= 63);
        }
    }
}

impl ConfigLoader<Self> for AppConfig {
    fn create_default() -> Self {
        Self::default()
    }

    fn config_prefix() -> &'static str {
        "LAZARET"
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

/// Load configuration from environment and config files.
///
/// # Errors
///
/// Returns [`ConfigError`] if the configuration cannot be loaded.
pub fn load_config() -> Result<AppConfig, ConfigError> {
    load_config_fresh::<AppConfig>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_legacy_configuration_keeps_plaintext_url() {
        let config: RedisConfig = serde_json::from_value(serde_json::json!({
            "hostname": "redis", "port": 6379
        }))
        .expect("legacy Redis config");
        assert!(!config.tls_enabled);
        assert!(config.tls_ca_cert_path.is_none());
        assert_eq!(config.url().expect("valid URL"), "redis://redis:6379");
    }

    #[test]
    fn redis_tls_configuration_uses_rediss() {
        let config: RedisConfig = serde_json::from_value(serde_json::json!({
            "hostname": "redis", "port": 6379,
            "tls_enabled": true, "tls_ca_cert_path": "/run/ca.crt"
        }))
        .expect("TLS Redis config");
        assert_eq!(config.url().expect("valid URL"), "rediss://redis:6379");
    }

    #[test]
    fn redis_rejects_inconsistent_tls_configuration() {
        for fields in [
            serde_json::json!({"tls_enabled": true}),
            serde_json::json!({"tls_enabled": true, "tls_ca_cert_path": ""}),
            serde_json::json!({"tls_ca_cert_path": "/run/ca.crt"}),
        ] {
            let config: RedisConfig = serde_json::from_value(fields).expect("typed config");
            assert!(config.url().is_err());
        }
    }

    #[test]
    fn redis_hostname_cannot_supply_url_options_or_credentials() {
        for hostname in [
            "redis/#insecure",
            "rediss://redis",
            "user@redis",
            "redis?x=1",
            "",
            "redis:6379",
        ] {
            let config = RedisConfig {
                hostname: hostname.into(),
                ..RedisConfig::default()
            };
            assert!(config.url().is_err(), "hostname accepted URL syntax");
        }
        let config = RedisConfig {
            hostname: "[::1]".into(),
            ..RedisConfig::default()
        };
        assert_eq!(config.url().expect("IPv6 URL"), "redis://[::1]:6379");
    }

    #[test]
    fn redis_read_password_validates_optional_file_contents() {
        let mut cfg = RedisConfig::default();
        assert_eq!(cfg.read_password().unwrap(), None);

        let dir = std::env::temp_dir().join(format!("lazaret-redis-pw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pw_file = dir.join("redis.pw");
        std::fs::write(&pw_file, "s3cret-acl-pass\r\n").unwrap();
        cfg.password_file = Some(pw_file.clone());
        assert_eq!(
            cfg.read_password().unwrap().as_deref(),
            Some("s3cret-acl-pass")
        );

        std::fs::write(&pw_file, "\n").unwrap();
        assert!(cfg.read_password().is_err());

        cfg.password_file = Some(dir.join("missing.pw"));
        assert!(cfg.read_password().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vault_token_is_deserializable_but_never_debugged_or_serialized() {
        let token = "private-bearer-sentinel";
        let config: VaultConfig = serde_json::from_value(serde_json::json!({
            "token": token, "ca_cert_path": "/run/ca.crt"
        }))
        .expect("valid config");
        assert_eq!(config.token, token);
        assert!(!format!("{config:?}").contains(token));
        let serialized = serde_json::to_value(&config).expect("serialize");
        assert!(serialized.get("token").is_none());
        assert_eq!(serialized["ca_cert_path"], "/run/ca.crt");
    }

    #[test]
    fn identity_config_is_not_iam_jwt() {
        let identity = IdentityConfig::default();
        assert_eq!(identity.session_ttl_minutes, DEFAULT_SESSION_TTL_MINUTES);
        assert_eq!(identity.cert_ttl_hours, DEFAULT_CERT_TTL_HOURS);
        assert!(identity.session_signing_key_pem.is_none());
        assert!(
            identity.ca_cert_pem_path.is_empty(),
            "default identity must not specify a CA certificate path"
        );
        assert!(
            identity.ca_key_pem_path.is_empty(),
            "default identity must not specify a CA key path"
        );
        let app = AppConfig::default();
        assert!(app.identity.session_signing_key_pem.is_none());
        assert!(
            app.identity.ca_cert_pem_path.is_empty(),
            "default application identity must not specify a CA certificate path"
        );
        assert!(
            app.identity.ca_key_pem_path.is_empty(),
            "default application identity must not specify a CA key path"
        );
        assert_ne!(
            format!("{:?}", app.identity),
            format!("{:?}", app.auth),
            "[identity] must stay distinct from [auth.jwt]"
        );
    }
}
