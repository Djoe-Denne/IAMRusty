//! Deployment policy for stored password verifiers. No key material in configuration.
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf};
use uuid::Uuid;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(tag = "profile", rename_all = "snake_case", deny_unknown_fields)]
pub enum PasswordVerifier {
    #[default]
    Unconfigured,
    Standard(SoftwareAuthority),
    Hardened,
    Max,
    /// Only accepted by the isolated fixture build. Never selected implicitly.
    IsolatedFixture,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareAuthority {
    pub origin: String,
    pub tls_group: String,
    pub ca_file: PathBuf,
    pub token_file: PathBuf,
    pub key_id: Uuid,
    pub version: u32,
    /// Only version N-1 is eligible during the explicit overlap.
    pub previous_until: Option<i64>,
    pub workers: usize,
}

impl fmt::Debug for PasswordVerifier {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("PasswordVerifier([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::PasswordVerifier;
    use crate::AppConfig;
    use rustycog::config::{Config, ConfigLoader, Environment, File, FileFormat};
    use serde_json::json;

    #[test]
    fn operator_inputs_complete_the_development_profile_with_the_iam_prefix() {
        let fields = [
            ("PROFILE", "standard"),
            ("TLS_GROUP", "X25519MLKEM768"),
            ("WORKERS", "2"),
            ("CA_FILE", "/run/iam-verifier/ca.crt"),
            ("TOKEN_FILE", "/run/iam-verifier/token"),
            ("ORIGIN", "https://verifier.example.invalid:8200"),
            ("KEY_ID", "4ed39f81-47fa-412f-98a7-a7fe9b977806"),
            ("VERSION", "1"),
        ];
        let settings = fields
            .into_iter()
            .map(|(key, value)| (format!("IAM_PASSWORD_VERIFIER__{key}"), value.to_owned()))
            .collect();
        let env = Environment::with_prefix(AppConfig::config_prefix())
            .prefix_separator("_")
            .separator("__")
            .try_parsing(true)
            .source(Some(settings));
        let app = Config::builder()
            .add_source(File::from_str(
                include_str!("../../config/development.toml"),
                FileFormat::Toml,
            ))
            .add_source(env)
            .build()
            .unwrap()
            .try_deserialize::<AppConfig>()
            .unwrap();
        let PasswordVerifier::Standard(profile) = app.password_verifier else {
            panic!("operator settings must select the standard verifier")
        };
        assert_eq!((profile.workers, profile.version), (2, 1));
        assert_eq!(profile.tls_group, "X25519MLKEM768");
        assert_eq!(profile.origin, "https://verifier.example.invalid:8200");
        assert_eq!(
            profile.ca_file,
            std::path::Path::new("/run/iam-verifier/ca.crt")
        );
        assert_eq!(
            profile.token_file,
            std::path::Path::new("/run/iam-verifier/token")
        );
        assert!(profile.previous_until.is_none());
    }

    #[test]
    fn explicit_verifier_policy_never_interprets_unknown_material_as_a_fallback() {
        for value in [
            json!({}),
            json!({"profile":"unknown"}),
            json!({"profile":"standard"}),
            json!({"profile":"standard","key":"inline"}),
        ] {
            assert!(serde_json::from_value::<PasswordVerifier>(value).is_err());
        }
        let standard = json!({
            "profile":"standard","origin":"https://verifier.example.invalid:8200",
            "tls_group":"X25519MLKEM768",
            "ca_file":"/etc/test/ca","token_file":"/etc/test/role",
            "key_id":"4ed39f81-47fa-412f-98a7-a7fe9b977806","version":1,"workers":2
        });
        let parsed: PasswordVerifier = serde_json::from_value(standard.clone()).unwrap();
        assert!(matches!(parsed, PasswordVerifier::Standard(_)));
        assert!(!format!("{parsed:?}").contains("verifier.example"));
        let mut unsupported = standard;
        unsupported["memory_kib"] = json!(64);
        assert!(serde_json::from_value::<PasswordVerifier>(unsupported).is_err());
    }
}
