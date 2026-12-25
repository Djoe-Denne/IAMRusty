//! Explicit replicated browser admission settings. Secrets never enter snapshots.
//!
//! The shared IAM loader maps `[browser]` to `IAM_BROWSER__REPLICATED_ACCOUNT`,
//! `IAM_BROWSER__CHALLENGE_KEY`, `IAM_BROWSER__CHALLENGE_GENERATION` and
//! `IAM_BROWSER__REPLAY_DSN`. These replace the old setup-only flat
//! `IAM_BROWSER_*` inputs; do not enable only the retired flat opt-in.
//! Inject key and DSN through secret environment sources rather than checked-in
//! configuration. Serialized configuration deliberately cannot restore secrets.
use crate::{AppConfig, SecretError};
use iam_domain::port::browser_link::BrowserLinkRecency;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

const MAXIMUM_LINK_AUTH_AGE_SECONDS: u32 = 600;

/// Link is disabled unless explicitly enabled with a positive duration.
/// The configured duration cannot exceed the approved ten-minute maximum.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserLinkConfig {
    pub enabled: bool,
    pub maximum_auth_age_seconds: Option<NonZeroU32>,
}

impl BrowserLinkConfig {
    /// Resolve an explicitly enabled, validated policy for injection into IAM.
    ///
    /// # Errors
    /// Enabled configuration without a positive duration or with a duration
    /// longer than ten minutes is rejected.
    pub fn policy(&self) -> Result<Option<BrowserLinkRecency>, SecretError> {
        if !self.enabled {
            return Ok(None);
        }
        self.maximum_auth_age_seconds
            .filter(|seconds| seconds.get() <= MAXIMUM_LINK_AUTH_AGE_SECONDS)
            .map(BrowserLinkRecency::new)
            .map(Some)
            .ok_or_else(|| SecretError::InvalidFormat("BROWSER_LINK_POLICY_INVALID".into()))
    }
}

/// Secret input with deliberately redacted debug output and no serialization.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct BrowserSecret(String);

impl std::fmt::Debug for BrowserSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl BrowserSecret {
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserSessionConfig {
    pub link: BrowserLinkConfig,
    pub replicated_account: bool,
    #[serde(skip_serializing)]
    pub challenge_key: Option<BrowserSecret>,
    pub challenge_generation: Option<uuid::Uuid>,
    #[serde(skip_serializing)]
    pub replay_dsn: Option<BrowserSecret>,
}

impl AppConfig {
    /// Validate the complete opt-in before constructing the browser adapters.
    ///
    /// # Errors
    /// Returns an opaque error for missing secrets, generation or trust boundaries.
    /// Cryptographic key and TLS DSN validation is completed by the adapter.
    pub fn validate_browser_admission(&self) -> Result<(), SecretError> {
        if !self.browser.replicated_account {
            return Ok(());
        }
        let configured = !self.auth.mesh.trusted_gateway_san.trim().is_empty()
            && self.session_fallback.is_some()
            && self
                .browser
                .challenge_generation
                .is_some_and(|generation| !generation.is_nil())
            && self
                .browser
                .challenge_key
                .as_ref()
                .is_some_and(|s| !s.expose().is_empty())
            && self
                .browser
                .replay_dsn
                .as_ref()
                .is_some_and(|s| !s.expose().is_empty());
        if !configured {
            return Err(SecretError::InvalidFormat(
                "BROWSER_ADMISSION_INVALID".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, BrowserLinkConfig, BrowserSessionConfig};

    #[test]
    fn link_policy_requires_opt_in_and_positive_duration() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(BrowserLinkConfig::default().policy()?.is_none());
        let disabled: BrowserLinkConfig =
            serde_json::from_value(serde_json::json!({"maximum_auth_age_seconds": 42}))?;
        assert!(disabled.policy()?.is_none());

        let incomplete: BrowserLinkConfig =
            serde_json::from_value(serde_json::json!({"enabled": true}))?;
        assert!(incomplete.policy().is_err());
        assert!(
            serde_json::from_value::<BrowserLinkConfig>(serde_json::json!({
                "enabled": true, "maximum_auth_age_seconds": 0
            }))
            .is_err()
        );

        let enabled: BrowserLinkConfig = serde_json::from_value(serde_json::json!({
            "enabled": true, "maximum_auth_age_seconds": 42
        }))?;
        assert!(enabled.policy()?.is_some());
        Ok(())
    }

    #[test]
    fn enabled_link_policy_cannot_exceed_ten_minutes() -> Result<(), Box<dyn std::error::Error>> {
        let at_limit: BrowserLinkConfig = serde_json::from_value(serde_json::json!({
            "enabled": true, "maximum_auth_age_seconds": 600
        }))?;
        assert_eq!(
            at_limit
                .policy()?
                .map(|policy| policy.maximum_age_seconds().get()),
            Some(600)
        );

        let above_limit: BrowserLinkConfig = serde_json::from_value(serde_json::json!({
            "enabled": true, "maximum_auth_age_seconds": 601
        }))?;
        assert!(above_limit.policy().is_err());
        Ok(())
    }

    #[test]
    fn browser_secrets_are_redacted_and_not_serialized() {
        let settings: BrowserSessionConfig = serde_json::from_value(serde_json::json!({
            "replicated_account": true,
            "challenge_key": "synthetic-challenge-secret",
            "challenge_generation": "11111111-2222-4333-8444-555555555555",
            "replay_dsn": "synthetic-private-dsn",
        }))
        .expect("typed browser settings");
        let debug = format!("{settings:?}");
        let serialized = serde_json::to_string(&settings).expect("config snapshot");
        for secret in ["synthetic-challenge-secret", "synthetic-private-dsn"] {
            assert!(!debug.contains(secret));
            assert!(!serialized.contains(secret));
        }
        assert!(serde_json::from_value::<BrowserSessionConfig>(
            serde_json::json!({"replicated_account": "perhaps"})
        )
        .is_err());
        assert!(serde_json::from_value::<BrowserSessionConfig>(
            serde_json::json!({"challenge_generation": "not-a-generation"})
        )
        .is_err());
    }

    #[test]
    fn browser_admission_is_off_by_default_and_incomplete_opt_in_fails_closed() {
        let mut config = AppConfig::default();
        assert!(!config.browser.replicated_account);
        assert!(config.validate_browser_admission().is_ok());
        config.browser.replicated_account = true;
        assert!(config.validate_browser_admission().is_err());
    }

    #[test]
    fn browser_admission_requires_every_input_and_both_trust_boundaries() {
        let browser = serde_json::from_value(serde_json::json!({
            "replicated_account": true,
            "challenge_key": "synthetic-challenge-secret",
            "challenge_generation": "11111111-2222-4333-8444-555555555555",
            "replay_dsn": "synthetic-private-dsn",
        }))
        .expect("typed browser settings");
        let mut config = AppConfig {
            browser,
            session_fallback: Some(crate::SessionFallbackConfig {
                token_env: Some("FIXTURE_FALLBACK_TOKEN".into()),
                max_connections: 1,
                concurrency: 1,
                spacing_ms: 1,
                response_ms: 100,
                response_margin_ms: 1,
                checkout_ms: 10,
                statement_ms: 10,
                cleanup_ms: 10,
            }),
            ..AppConfig::default()
        };
        config.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
        assert!(config.validate_browser_admission().is_ok());
        for missing in 0..6 {
            let mut incomplete = config.clone();
            match missing {
                0 => incomplete.browser.challenge_generation = None,
                1 => incomplete.browser.challenge_generation = Some(uuid::Uuid::nil()),
                2 => incomplete.browser.challenge_key = None,
                3 => incomplete.browser.replay_dsn = None,
                4 => incomplete.session_fallback = None,
                _ => incomplete.auth.mesh.trusted_gateway_san.clear(),
            }
            assert!(incomplete.validate_browser_admission().is_err());
        }
    }
}
