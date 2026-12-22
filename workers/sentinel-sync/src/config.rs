//! Typed configuration for the sentinel-sync worker.
//!
//! The worker reuses `rustycog-config`'s shared building blocks (logging,
//! queue, `OpenFGA`).

pub use rustycog::config::OpenFgaClientConfig as OpenFgaConfig;
use rustycog::config::{LoggingConfig, QueueConfig};
use serde::{Deserialize, Serialize};

/// Top-level configuration for the sentinel-sync worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelSyncConfig {
    #[serde(default)]
    pub logging: LoggingConfig,
    /// Queue (Kafka/SQS/Disabled) the worker consumes from.
    pub queue: QueueConfig,
    /// `OpenFGA` server the worker writes tuples into.
    pub openfga: OpenFgaConfig,
    /// Same explicit deployment provenance as each HTTP consumer.
    pub principal: rustycog::permission::PrincipalPolicy,
    /// Idempotency ledger configuration.
    #[serde(default)]
    pub idempotency: IdempotencyConfig,
    /// Required for live delivery. Offline reconciliation never acknowledges a journal.
    #[serde(default)]
    pub authorization: Option<AuthorizationConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationConfig {
    pub hive: authorization_journal::private::Endpoint,
    pub manifesto: authorization_journal::private::Endpoint,
}

/// Idempotency-ledger settings. The ledger records processed `event_id`s so
/// retries and replays never re-apply the same write.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdempotencyConfig {
    /// Backing store kind. Use `in-memory` for tests/local dev or `postgres`
    /// for durable processed-event state.
    #[serde(default = "default_backend")]
    pub backend: String,
    /// Postgres connection string when `backend = "postgres"`.
    #[serde(default)]
    pub database_url: Option<String>,
}

impl Default for IdempotencyConfig {
    fn default() -> Self {
        Self {
            backend: default_backend(),
            database_url: None,
        }
    }
}

fn default_backend() -> String {
    "in-memory".to_string()
}

impl SentinelSyncConfig {
    /// Load config from `config/sentinel-sync.toml` and `SENTINEL_SYNC_*`
    /// env vars (`prefix_separator = "_"` like rustycog-config: `SENTINEL_SYNC_OPENFGA__STORE_ID`).
    ///
    /// # Errors
    ///
    /// Returns an error if the file or environment cannot be parsed, or if
    /// deserialization into `SentinelSyncConfig` fails.
    pub fn load() -> Result<Self, rustycog::config::ConfigError> {
        use rustycog::config::{Config, Environment, File, FileFormat};

        let _ = rustycog::config::dotenv();

        let builder = Config::builder()
            .add_source(
                File::with_name("config/sentinel-sync")
                    .format(FileFormat::Toml)
                    .required(false),
            )
            .add_source(
                Environment::with_prefix("SENTINEL_SYNC")
                    .prefix_separator("_")
                    .separator("__")
                    .try_parsing(true),
            );

        let config = builder.build()?.try_deserialize::<Self>()?;
        rustycog::permission::PrincipalPolicy::new(
            config.principal.platform_issuer.clone(),
            config.principal.allow_historical_platform_issuer,
        )
        .map_err(|error| rustycog::config::ConfigError::Message(error.to_string()))?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::SentinelSyncConfig;
    use rustycog::config::{Config, File, FileFormat};

    #[test]
    fn local_full_default_projection_policy_is_explicit_and_aligned() {
        let source = include_str!("../tests/fixtures/local-projection.toml");
        let config: SentinelSyncConfig = Config::builder()
            .add_source(File::from_str(source, FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();
        assert_eq!(
            config.principal.platform_issuer,
            "http://127.0.0.1:8080/iam"
        );
        assert!(!config.principal.allow_historical_platform_issuer);
        assert!(rustycog::permission::PrincipalPolicy::new(
            config.principal.platform_issuer.clone(),
            config.principal.allow_historical_platform_issuer,
        )
        .is_ok());

        // Absence must still fail closed, rather than acquiring a default.
        let mut without_policy = serde_json::to_value(&config).unwrap();
        without_policy.as_object_mut().unwrap().remove("principal");
        assert!(serde_json::from_value::<SentinelSyncConfig>(without_policy).is_err());
    }
}
