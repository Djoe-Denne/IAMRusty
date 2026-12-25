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
    /// Activate managed provisioning only with current IAM and directory capabilities.
    #[serde(default)]
    pub provisioning: bool,
    /// Independently authenticated standalone directory transport.
    #[serde(default)]
    pub work_connect: Option<WorkDirectoryHttpConfig>,
    /// Dedicated Manifesto caller on the private standalone listener.
    #[serde(default)]
    pub project_peer: Option<ProjectPeer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectPeer {
    /// Digest of the verified client leaf certificate.
    pub client_leaf_sha256: [u8; 32],
    /// Digest of the independently generated project decision credential.
    pub token_sha256: [u8; 32],
    /// Optional, independently provisioned content action credential.
    #[serde(default)]
    pub custody_token_sha256: Option<[u8; 32]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDirectoryHttpConfig {
    /// Private HTTPS origin, without a path.
    pub origin: String,
    /// Dedicated leaf and private key for directory control.
    pub identity_file: String,
    /// Private CA bundle for `WorkConnect`.
    pub ca_file: String,
    /// Separate secret mount for the `WorkConnect` action credential.
    pub token_file: String,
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
    /// Optional legacy credential file path (omitted under mTLS-only admission).
    #[serde(default)]
    pub token_file: Option<String>,
    /// Separate token for IAM's current-link lookup.
    #[serde(default)]
    pub link_token_file: Option<String>,
    /// Total request deadline in seconds.
    pub timeout_seconds: u64,
}
