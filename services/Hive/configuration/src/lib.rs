use rustycog::config::{
    AuthConfig, HasDbConfig, HasLoggingConfig, HasOpenFgaConfig, HasQueueConfig, HasScalewayConfig,
    HasServerConfig, OpenFgaClientConfig,
};
use serde::{Deserialize, Serialize};

pub use rustycog::config::{
    load_config_fresh, AuthConfig as SharedAuthConfig, CommandConfig, ConfigError, ConfigLoader,
    DatabaseConfig, LoggingConfig, QueueConfig, ScalewayConfig, ServerConfig,
};

pub use rustycog::logger::setup_logging;

pub mod custody;
pub mod directory_enrollment;

/// IAM service configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IamServiceConfig {
    pub base_url: String,
    pub api_key: String,
    pub timeout_seconds: u64,
    /// Optional OIDC WIF / static workload identity (ADR-0307). Absent → static.
    #[serde(default)]
    pub workload: Option<WorkloadIdentityConfig>,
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

/// External Provider service configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalProviderServiceConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub timeout_seconds: u64,
    pub max_retries: u32,
}

/// Redis TLS + ACL configuration for authorization wake Pub/Sub.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeRedisConfig {
    pub redis_url: String,
    pub username: String,
    pub password_file: String,
    pub ca_file: String,
    pub channel: String,
}

/// Private authorization journal transport and cache invalidation settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationJournalConfig {
    pub sentinel_san: String,
    #[serde(default)]
    pub manifesto_san: Option<String>,
    #[serde(default)]
    pub wake: Option<WakeRedisConfig>,
}

/// Standalone peer settings for account lifecycle and organization archival cascade (ADR 0425).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountLifecycleConfig {
    /// Manifesto base URL used in standalone mode to cascade organization archival.
    #[serde(default)]
    pub manifesto_base_url: Option<String>,
    /// Bounded HTTP timeout in seconds for Manifesto archive cascade (`1..=5`).
    #[serde(default = "default_lifecycle_timeout")]
    pub timeout_seconds: u64,
    /// Optional CA bundle path for standalone Manifesto mTLS verification.
    #[serde(default)]
    pub manifesto_ca_file: Option<String>,
    /// Optional client certificate PEM path for standalone Manifesto mTLS.
    #[serde(default)]
    pub manifesto_client_cert_file: Option<String>,
    /// Optional client private key PEM path for standalone Manifesto mTLS.
    #[serde(default)]
    pub manifesto_client_key_file: Option<String>,
    /// Optional IAM peer client certificate DNS SAN allowed to call Hive internal lifecycle routes.
    #[serde(default)]
    pub iam_peer_san: Option<String>,
}

const fn default_lifecycle_timeout() -> u64 {
    3
}

impl Default for AccountLifecycleConfig {
    fn default() -> Self {
        Self {
            manifesto_base_url: None,
            timeout_seconds: default_lifecycle_timeout(),
            manifesto_ca_file: None,
            manifesto_client_cert_file: None,
            manifesto_client_key_file: None,
            iam_peer_san: None,
        }
    }
}

/// Main application configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedAddressConfig {
    pub origin: String,
    pub iam_ca_file: String,
    pub identity_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    /// Server configuration
    pub server: ServerConfig,
    /// Shared authentication verifier configuration
    #[serde(default)]
    pub auth: AuthConfig,
    /// Database configuration
    pub database: DatabaseConfig,
    /// IAM service configuration
    pub iam_service: IamServiceConfig,
    #[serde(default)]
    pub verified_address: Option<VerifiedAddressConfig>,
    #[serde(default)]
    pub delivery_public_key: Option<String>,
    /// Opt in only with the IAM work administration capability available.
    #[serde(default)]
    pub work_administration_enabled: bool,
    /// Internal close coordinator. No browser routes are registered.
    #[serde(default)]
    pub directory_enrollment: directory_enrollment::DirectoryEnrollmentConfig,
    /// Operator allowlist for organization wrapping keys. Empty keeps writes closed.
    #[serde(default)]
    pub custody: Vec<custody::TransitProfile>,
    /// External Provider service configuration
    pub external_provider_service: ExternalProviderServiceConfig,
    /// Logging configuration
    pub logging: LoggingConfig,
    /// Scaleway configuration
    #[serde(default)]
    pub scaleway: ScalewayConfig,
    /// Command configuration
    #[serde(default)]
    pub command: CommandConfig,
    /// Queue configuration (Kafka, SQS, or Disabled)
    pub queue: QueueConfig,
    /// `OpenFGA` authorization checker configuration.
    #[serde(default)]
    pub openfga: OpenFgaClientConfig,
    /// Private authorization journal routes and Redis Pub/Sub cache invalidation.
    #[serde(default)]
    pub authorization: Option<AuthorizationJournalConfig>,
    /// Account lifecycle and organization archive cascade configuration.
    #[serde(default)]
    pub account_lifecycle: AccountLifecycleConfig,
}

/***********************************
 *  Default implementation
 *********************************/

impl Default for IamServiceConfig {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:8080".to_string(),
            api_key: String::new(),
            timeout_seconds: 10,
            workload: None,
        }
    }
}

impl Default for ExternalProviderServiceConfig {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:8080".to_string(),
            api_key: None,
            timeout_seconds: 10,
            max_retries: 3,
        }
    }
}

/***********************************
 *  ConfigLoader implementation
 *********************************/

impl ConfigLoader<Self> for AppConfig {
    fn create_default() -> Self {
        Self::default()
    }

    fn config_prefix() -> &'static str {
        "HIVE"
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

impl HasScalewayConfig for AppConfig {
    fn scaleway_config(&self) -> &ScalewayConfig {
        &self.scaleway
    }

    fn set_scaleway_config(&mut self, config: ScalewayConfig) {
        self.scaleway = config;
    }
}

impl HasOpenFgaConfig for AppConfig {
    fn openfga_config(&self) -> &OpenFgaClientConfig {
        &self.openfga
    }

    fn set_openfga_config(&mut self, config: OpenFgaClientConfig) {
        self.openfga = config;
    }
}

/// Load configuration from environment and config files.
///
/// This function caches the configuration to ensure consistent behavior,
/// especially for random port generation in database configuration.
///
/// # Errors
///
/// Returns [`ConfigError`] if the configuration cannot be loaded from the
/// environment or config files.
pub fn load_config() -> Result<AppConfig, ConfigError> {
    load_config_fresh::<AppConfig>()
}
