//! Settings for the independently authenticated IAM enrollment transport.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEnrollmentConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Required for standalone; omitted when a host capability is injected.
    #[serde(default)]
    pub http: Option<DirectoryEnrollmentHttpConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEnrollmentHttpConfig {
    /// Exact HTTPS origin of IAM's privately reachable standalone listener.
    pub origin: String,
    /// PEM certificate chain and key for the dedicated Hive enrollment peer.
    pub identity_file: String,
    /// PEM trust roots for IAM; public web trust roots are not used.
    pub iam_ca_file: String,
    /// File with the purpose-specific credential shared only with IAM.
    pub token_file: String,
    /// Total request deadline in seconds.
    pub timeout_seconds: u64,
}
