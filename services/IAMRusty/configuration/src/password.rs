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
    use serde_json::json;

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
