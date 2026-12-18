//! Operator-supplied projection of the coordinated deployment. No client
//! credentials, connector endpoints or browser decisions belong here.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkProtocol {
    Ldap,
    #[serde(rename = "ad")]
    ActiveDirectory,
    Saml,
    Oidc,
}

impl WorkProtocol {
    /// Both directory profiles use the bridge's proof-bound Login, Link and Test.
    #[must_use]
    pub const fn is_directory(self) -> bool {
        matches!(self, Self::Ldap | Self::ActiveDirectory)
    }
}

/// Approval and deployment must describe the same versioned trust material.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkConnectionVersion {
    pub version: u64,
    pub approved_fingerprint: [u8; 32],
    pub deployed_fingerprint: [u8; 32],
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkConnectionConfig {
    pub organization_id: Uuid,
    pub registration_id: Uuid,
    pub connection_id: Uuid,
    pub authority_id: Uuid,
    pub slug: String,
    pub protocol: WorkProtocol,
    /// Exact identity issuer, never a discovery or outbound request target.
    pub issuer: String,
    pub namespace: String,
    pub client_id: String,
    pub default_version: u64,
    pub versions: Vec<WorkConnectionVersion>,
}

impl std::fmt::Debug for WorkConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkConnectionConfig")
            .field("registration_id", &self.registration_id)
            .finish_non_exhaustive()
    }
}
