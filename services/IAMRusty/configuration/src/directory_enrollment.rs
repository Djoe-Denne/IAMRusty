//! Explicit opt-in; standalone HTTP credentials are separate from in-process authority.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEnrollmentConfig {
    /// Expose the private close capability to enabled internal adapters.
    #[serde(default)]
    pub enabled: bool,
    /// Absent for in-process only. Never mounted in the monolith router.
    #[serde(default)]
    pub http: Option<DirectoryEnrollmentHttpConfig>,
}

impl DirectoryEnrollmentConfig {
    /// # Errors
    /// Refuses enabled standalone enrollment without its private HTTP peer.
    pub const fn validate_standalone(&self) -> Result<(), &'static str> {
        if self.enabled && self.http.is_none() {
            return Err("Enabled standalone directory enrollment requires a private HTTP peer");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEnrollmentHttpConfig {
    /// Dedicated exact DNS SAN in Hive's verified client certificate.
    pub hive_client_san: String,
    /// SHA-256 of the dedicated client leaf DER, in unpadded base64url.
    pub hive_client_leaf_sha256: String,
    /// Optional legacy credential file path (ignored under mTLS-only admission).
    #[serde(default)]
    pub token_file: Option<String>,
    /// Optional legacy link credential file path (ignored under mTLS-only admission).
    #[serde(default)]
    pub link_token_file: Option<String>,
    /// Enable the confirmed-link lookup route without any static bearer header.
    #[serde(default)]
    pub link_enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::{DirectoryEnrollmentConfig, DirectoryEnrollmentHttpConfig};

    #[test]
    fn standalone_requires_a_peer_only_when_enabled() {
        assert_eq!(
            DirectoryEnrollmentConfig::default().validate_standalone(),
            Ok(())
        );
        let enabled = DirectoryEnrollmentConfig {
            enabled: true,
            http: None,
        };
        assert!(enabled.validate_standalone().is_err());
        let peer = DirectoryEnrollmentHttpConfig {
            hive_client_san: "hive-enrollment.example.invalid".into(),
            hive_client_leaf_sha256: "fixture".into(),
            token_file: None,
            link_token_file: None,
            link_enabled: true,
        };
        assert_eq!(
            DirectoryEnrollmentConfig {
                http: Some(peer),
                ..enabled
            }
            .validate_standalone(),
            Ok(())
        );
    }
}
