//! Federated `IdP` connector registry (`[idp]`).

use std::str::FromStr;

use iam_domain::entity::provider::Provider;
use serde::{Deserialize, Deserializer, Serialize};

/// Minimum HMAC secret length (bytes after trim). Same fail-closed rule as `HttpIdpConnector`.
const MIN_HMAC_SECRET_LEN: usize = 16;

/// Browser sign-in/LINK callback and signup callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdpRedirectFlow {
    /// `/callback` (login and link).
    Callback,
    /// `/signup-callback`.
    Signup,
    /// `/test-callback` for a registered work connection only.
    Test,
}

/// One connector entry from `[[idp.connectors]]`.
#[derive(Clone, Serialize, Deserialize)]
pub struct IdpConnectorConfig {
    /// Provider slug (`github`, `gitlab`, …).
    pub id: String,
    /// Instance base URL including its prefix (`http://127.0.0.1:3000/oauth-connect/github`).
    pub base_url: String,
    /// HMAC secret. Never log this field.
    pub hmac_secret: String,
    /// Registered browser redirect URIs.
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    /// Enable only after the deployed receiver supports S256. Never infer capability from a URL.
    #[serde(default)]
    pub pkce_supported: bool,
}

impl std::fmt::Debug for IdpConnectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdpConnectorConfig")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("hmac_secret", &"***")
            .field("redirect_uris", &self.redirect_uris)
            .field("pkce_supported", &self.pkce_supported)
            .finish()
    }
}

impl IdpConnectorConfig {
    /// Pick the allowlisted redirect URI whose last path segment matches `flow`.
    ///
    /// Invalid URLs are skipped. The original allowlisted string is returned.
    #[must_use]
    pub fn redirect_uri(&self, flow: IdpRedirectFlow) -> Option<&str> {
        let wanted = match flow {
            IdpRedirectFlow::Callback => "callback",
            IdpRedirectFlow::Signup => "signup-callback",
            IdpRedirectFlow::Test => "test-callback",
        };
        self.redirect_uris.iter().find_map(|uri| {
            (last_path_segment(uri).as_deref() == Some(wanted)).then_some(uri.as_str())
        })
    }
}

/// `[idp]` section. Missing section deserializes as empty connectors.
///
/// Empty `Default` is valid for unit structs. Boot (`validate` / setup) rejects empty
/// registries and HMAC secrets shorter than 16 bytes.
#[derive(Debug, Clone, Serialize, Default)]
pub struct IdpConfig {
    /// Per-slug connector registry.
    pub connectors: Vec<IdpConnectorConfig>,
}

impl<'de> Deserialize<'de> for IdpConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct RawIdpConfig {
            #[serde(default)]
            connectors: Vec<IdpConnectorConfig>,
        }
        let raw = RawIdpConfig::deserialize(deserializer)?;
        let config = Self {
            connectors: raw.connectors,
        };
        config
            .ensure_unique_connector_ids()
            .map_err(serde::de::Error::custom)?;
        Ok(config)
    }
}

impl IdpConfig {
    /// Reject duplicate connector ids (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns a message when two connectors share the same `id`.
    pub fn ensure_unique_connector_ids(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for connector in &self.connectors {
            let id = connector.id.to_ascii_lowercase();
            if !seen.insert(id) {
                return Err(format!("duplicate IdP connector id: {}", connector.id));
            }
        }
        Ok(())
    }

    /// Fail closed unless every registry line is complete and charset-ok.
    ///
    /// # Errors
    ///
    /// Returns a message when the registry is empty, an `id` is illegal or duplicated,
    /// `base_url` is empty, HMAC is shorter than 16 bytes after trim, or `redirect_uris`
    /// for the GitHub browser connector do not resolve sign-in and signup.
    /// Validate connector declarations, rejecting placeholder HMAC secrets in verified mode.
    ///
    /// # Errors
    /// Returns a diagnostic when connectors are missing, malformed, or use unsafe secrets.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_for_mode(crate::security::SecurityMode::IsolatedTest)
    }

    /// Mode-aware connector validation enforced at IAM startup.
    ///
    /// # Errors
    /// Rejects empty, short, duplicate, invalid, or (in `Verified` mode) placeholder HMAC secrets.
    pub fn validate_for_mode(&self, mode: crate::security::SecurityMode) -> Result<(), String> {
        if self.connectors.is_empty() {
            return Err("idp.connectors must not be empty".to_string());
        }
        self.ensure_unique_connector_ids()?;
        for connector in &self.connectors {
            Provider::from_str(&connector.id)
                .map_err(|_| format!("illegal IdP connector id: {}", connector.id))?;
            if connector.base_url.trim().is_empty() {
                return Err(format!(
                    "base_url for IdP connector {} must not be empty",
                    connector.id
                ));
            }
            let trimmed = connector.hmac_secret.trim();
            if trimmed.is_empty() {
                return Err(format!(
                    "hmac_secret for IdP connector {} must not be empty",
                    connector.id
                ));
            }
            if trimmed.len() < MIN_HMAC_SECRET_LEN {
                return Err(format!(
                    "hmac_secret for IdP connector {} must be at least {MIN_HMAC_SECRET_LEN} bytes",
                    connector.id
                ));
            }
            if mode == crate::security::SecurityMode::Verified {
                let lower = trimmed.to_ascii_lowercase();
                let placeholder = [
                    "change-me",
                    "changeme",
                    "placeholder",
                    "example",
                    "test-hmac",
                ]
                .iter()
                .any(|marker| lower.contains(marker));
                if placeholder || trimmed.len() < 32 {
                    return Err(format!(
                        "hmac_secret for IdP connector {} must be a provisioned non-placeholder secret (>= 32 bytes) in verified mode",
                        connector.id
                    ));
                }
            }
            if connector.id.eq_ignore_ascii_case("github") {
                for (flow, path) in [
                    (IdpRedirectFlow::Callback, "callback"),
                    (IdpRedirectFlow::Signup, "signup-callback"),
                ] {
                    if connector.redirect_uri(flow).is_none() {
                        return Err(format!(
                            "redirect_uris for IdP connector {} must include a {path} URI",
                            connector.id
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// True when a connector id matches `slug` (case-insensitive).
    #[must_use]
    pub fn has_connector(&self, slug: &str) -> bool {
        self.connectors
            .iter()
            .any(|connector| connector.id.eq_ignore_ascii_case(slug))
    }

    /// Connector config for `slug`.
    #[must_use]
    pub fn connector(&self, slug: &str) -> Option<&IdpConnectorConfig> {
        self.connectors
            .iter()
            .find(|connector| connector.id.eq_ignore_ascii_case(slug))
    }

    /// Redirect URI for `slug` and `flow`.
    #[must_use]
    pub fn redirect_uri(&self, slug: &str, flow: IdpRedirectFlow) -> Option<&str> {
        self.connector(slug)?.redirect_uri(flow)
    }
}

/// Last path segment of `uri`, or `None` if the URI cannot be parsed.
fn last_path_segment(uri: &str) -> Option<String> {
    let parsed = url::Url::parse(uri).ok()?;
    parsed
        .path_segments()?
        .next_back()
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connector(id: &str, hmac: &str) -> IdpConnectorConfig {
        IdpConnectorConfig {
            id: id.to_string(),
            base_url: "http://127.0.0.1:3000/github-connect".to_string(),
            hmac_secret: hmac.to_string(),
            pkce_supported: false,
            redirect_uris: vec![
                "http://127.0.0.1:8081/iam/api/auth/github/callback".to_string(),
                "http://127.0.0.1:8081/iam/api/auth/github/signup-callback".to_string(),
            ],
        }
    }

    #[test]
    fn picks_sign_in_callback_vs_signup() {
        let connector = connector("github", "iam-idp-connect-test-hmac");
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Callback),
            Some("http://127.0.0.1:8081/iam/api/auth/github/callback")
        );
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Signup),
            Some("http://127.0.0.1:8081/iam/api/auth/github/signup-callback")
        );
    }

    #[test]
    fn picks_callback_without_iam_prefix() {
        let connector = IdpConnectorConfig {
            id: "github".to_string(),
            base_url: String::new(),
            hmac_secret: "iam-idp-connect-test-hmac".to_string(),
            pkce_supported: false,
            redirect_uris: vec![
                "http://127.0.0.1:8081/api/auth/github/callback".to_string(),
                "http://127.0.0.1:8081/api/auth/github/signup-callback".to_string(),
            ],
        };
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Callback),
            Some("http://127.0.0.1:8081/api/auth/github/callback")
        );
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Signup),
            Some("http://127.0.0.1:8081/api/auth/github/signup-callback")
        );
    }

    #[test]
    fn ignores_callback_substring_decoys() {
        let real_callback = "http://127.0.0.1:8081/iam/api/auth/github/callback";
        let real_signup = "http://127.0.0.1:8081/iam/api/auth/github/signup-callback";
        let connector = IdpConnectorConfig {
            id: "github".to_string(),
            base_url: "http://127.0.0.1:3000/github-connect".to_string(),
            hmac_secret: "iam-idp-connect-test-hmac".to_string(),
            pkce_supported: false,
            redirect_uris: vec![
                "http://evil.example/?next=/callback".to_string(),
                "http://evil.example/callback.attacker".to_string(),
                real_signup.to_string(),
                real_callback.to_string(),
            ],
        };
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Callback),
            Some(real_callback)
        );
        assert_eq!(
            connector.redirect_uri(IdpRedirectFlow::Signup),
            Some(real_signup)
        );
        assert_ne!(
            connector.redirect_uri(IdpRedirectFlow::Callback),
            connector.redirect_uri(IdpRedirectFlow::Signup)
        );
    }

    #[test]
    fn debug_hides_hmac_secret() {
        let connector = connector("github", "super-secret");
        let debug = format!("{connector:?}");
        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("***"));
    }

    #[test]
    fn deserialize_rejects_duplicate_connector_ids() {
        let json = r#"{
            "connectors": [
                {"id": "github", "base_url": "http://a", "hmac_secret": "one"},
                {"id": "GitHub", "base_url": "http://b", "hmac_secret": "two"}
            ]
        }"#;
        let err = serde_json::from_str::<IdpConfig>(json).expect_err("duplicate id");
        assert!(err.to_string().contains("duplicate IdP connector id"));
    }

    #[test]
    fn deserialize_accepts_unique_connector_ids() {
        let json = r#"{
            "connectors": [
                {"id": "github", "base_url": "http://a", "hmac_secret": "one"},
                {"id": "gitlab", "base_url": "http://b", "hmac_secret": "two"}
            ]
        }"#;
        let config: IdpConfig = serde_json::from_str(json).expect("unique ids");
        assert_eq!(config.connectors.len(), 2);
    }

    #[test]
    fn default_empty_is_ok_for_unit_structs() {
        let config = IdpConfig::default();
        assert!(config.connectors.is_empty());
        assert!(config.validate().is_err());
    }

    #[test]
    fn validate_rejects_empty_connectors() {
        let err = IdpConfig::default().validate().expect_err("empty registry");
        assert!(err.contains("must not be empty"));
    }

    #[test]
    fn validate_rejects_short_hmac() {
        let config = IdpConfig {
            connectors: vec![connector("github", "fifteen-bytes!!")],
        };
        let err = config.validate().expect_err("short hmac");
        assert!(err.contains("at least 16"));
        assert_eq!("fifteen-bytes!!".len(), 15);
    }

    #[test]
    fn validate_accepts_hmac_of_16_bytes() {
        let config = IdpConfig {
            connectors: vec![connector("github", "sixteen-bytes-ok")],
        };
        config.validate().expect("16-byte hmac");
    }

    #[test]
    fn validate_for_mode_rejects_placeholders_and_short_secrets_in_verified_mode() {
        for bad in [
            "change-me-set-via-env-github",
            "iam-idp-connect-test-hmac",
            "sixteen-bytes-ok",
        ] {
            let config = IdpConfig {
                connectors: vec![connector("github", bad)],
            };
            assert!(
                config
                    .validate_for_mode(crate::security::SecurityMode::Verified)
                    .is_err(),
                "expected rejection for {bad:?}"
            );
        }
        let good = IdpConfig {
            connectors: vec![connector(
                "github",
                "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432",
            )],
        };
        assert!(good
            .validate_for_mode(crate::security::SecurityMode::Verified)
            .is_ok());
    }

    #[test]
    fn validate_rejects_partial_redirect_uris() {
        let mut only_callback = connector("github", "sixteen-bytes-ok");
        only_callback.redirect_uris =
            vec!["http://127.0.0.1:8081/iam/api/auth/github/callback".to_string()];
        let err = IdpConfig {
            connectors: vec![only_callback],
        }
        .validate()
        .expect_err("partial redirect_uris");
        assert!(err.contains("signup-callback"));
    }

    #[test]
    fn validate_accepts_current_github_redirects_and_workload_only_connector() {
        let mut gitlab = connector("gitlab", "sixteen-bytes-ok");
        gitlab.redirect_uris.clear();
        IdpConfig {
            connectors: vec![connector("github", "sixteen-bytes-ok"), gitlab],
        }
        .validate()
        .expect("only the browser provider requires browser callbacks");
    }

    #[test]
    fn validate_rejects_empty_base_url() {
        let mut empty_base = connector("github", "sixteen-bytes-ok");
        empty_base.base_url = "   ".to_string();
        let err = IdpConfig {
            connectors: vec![empty_base],
        }
        .validate()
        .expect_err("empty base_url");
        assert!(err.contains("base_url"));
    }

    #[test]
    fn validate_rejects_illegal_id() {
        let err = IdpConfig {
            connectors: vec![connector("hugging-face", "sixteen-bytes-ok")],
        }
        .validate()
        .expect_err("illegal id");
        assert!(err.contains("illegal IdP connector id"));
    }
}
