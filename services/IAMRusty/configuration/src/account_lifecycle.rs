//! Account lifecycle configuration for `IAMRusty` (ADR 0425).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Default grace period (days) between `pending_deletion` and definitive erasure.
pub const DEFAULT_DELETION_GRACE_DAYS: u32 = 30;
/// Minimum allowed grace window (days).
pub const MIN_DELETION_GRACE_DAYS: u32 = 1;
/// Maximum allowed grace window (days).
pub const MAX_DELETION_GRACE_DAYS: u32 = 365;

/// Optional outbound peer configuration for standalone Hive/Manifesto lifecycle calls.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LifecyclePeerConfig {
    /// Base URL for the peer service (e.g. `https://hive.internal:8082`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// File containing the shared/rotated mTLS peer capability token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<PathBuf>,
    /// Optional CA bundle path for peer TLS verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<PathBuf>,
    /// Optional client certificate PEM path for mTLS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_cert_file: Option<PathBuf>,
    /// Optional client key PEM path for mTLS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key_file: Option<PathBuf>,
}

/// Account suspension, pending deletion, and definitive erasure configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountLifecycleConfig {
    /// Grace window in days before `pending_deletion` becomes eligible for erasure.
    #[serde(default = "default_deletion_grace_days")]
    pub deletion_grace_days: u32,
    /// Interval in seconds for the background due-erasure sweep.
    #[serde(default = "default_erasure_sweep_interval_secs")]
    pub erasure_sweep_interval_secs: u64,
    /// Optional standalone Hive internal lifecycle peer.
    #[serde(default)]
    pub hive: LifecyclePeerConfig,
    /// Optional standalone Manifesto internal lifecycle peer.
    #[serde(default)]
    pub manifesto: LifecyclePeerConfig,
    /// Allowed peer SAN for calling IAM's internal `/erasure/run-due` endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal_erasure_peer_san: Option<String>,
}

const fn default_deletion_grace_days() -> u32 {
    DEFAULT_DELETION_GRACE_DAYS
}

const fn default_erasure_sweep_interval_secs() -> u64 {
    60
}

impl Default for AccountLifecycleConfig {
    fn default() -> Self {
        Self {
            deletion_grace_days: DEFAULT_DELETION_GRACE_DAYS,
            erasure_sweep_interval_secs: default_erasure_sweep_interval_secs(),
            hive: LifecyclePeerConfig::default(),
            manifesto: LifecyclePeerConfig::default(),
            internal_erasure_peer_san: None,
        }
    }
}

impl AccountLifecycleConfig {
    /// Return the clamped grace window in days (`1..=365`).
    #[must_use]
    pub fn effective_grace_days(&self) -> u32 {
        self.deletion_grace_days
            .clamp(MIN_DELETION_GRACE_DAYS, MAX_DELETION_GRACE_DAYS)
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountLifecycleConfig, DEFAULT_DELETION_GRACE_DAYS};

    #[test]
    fn grace_days_defaults_to_thirty_and_clamps_extremes() {
        let mut cfg = AccountLifecycleConfig::default();
        assert_eq!(cfg.effective_grace_days(), DEFAULT_DELETION_GRACE_DAYS);
        cfg.deletion_grace_days = 0;
        assert_eq!(cfg.effective_grace_days(), 1);
        cfg.deletion_grace_days = 9999;
        assert_eq!(cfg.effective_grace_days(), 365);
    }
}
