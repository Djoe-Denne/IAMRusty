//! Strict boot-time configuration for `WorkConnect`.

use rustycog::{
    config::{HasLoggingConfig, LoggingConfig, ServerConfig},
    core::error::DomainError,
};
use serde::Deserialize;
use std::{collections::HashSet, env, fs, path::PathBuf};
use url::Url;
use uuid::Uuid;

/// One service deployment. Secret values are never serialized or debug-printed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Standard `RustyCog` listener.
    pub server: ServerConfig,
    /// Standard `RustyCog` logging settings.
    #[serde(default)]
    pub logging: LoggingConfig,
    /// Standard command settings. Single-use operations never retry.
    #[serde(default)]
    pub command: rustycog::config::CommandConfig,
    /// File containing the private PostgreSQL writer URL.
    pub database_url_file: PathBuf,
    /// Browser-facing origin, with no path.
    pub origin: String,
    /// The complete set of trusted connections.
    pub connections: Vec<Instance>,
}

/// Authority and back-channel client registration.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// Stable slug, unique across the IAM registry.
    pub slug: String,
    /// The owning organization.
    pub organization: Uuid,
    /// Unique `OAuthConnect` client ID.
    pub client_id: String,
    /// File containing the dedicated client credential.
    pub client_secret_file: PathBuf,
    /// PEM RSA private signing key, separate from IAM keys.
    pub signing_key_file: PathBuf,
    /// Exact, absolute IAM callback.
    pub redirect_uri: String,
    /// Dedicated, exact IAM Test callback for work registrations.
    pub test_redirect_uri: Option<String>,
    /// Dedicated IAM Signup callback for registrations that also support Test.
    pub signup_redirect_uri: Option<String>,
    /// Upstream protocol, never supplied by a browser.
    pub provider: Provider,
}

/// A closed set of protocol-specific settings.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Provider {
    /// Directory with entries immediately below a known people subtree.
    Ldap {
        /// TLS endpoint.
        endpoint: String,
        /// Parent DN for uid entries.
        people_dn: String,
        /// PEM CA for this directory only.
        ca_file: PathBuf,
    },
    /// AD DS only. Never inferred from the server or a submitted login.
    #[serde(rename = "ad_ds")]
    AdDs {
        /// Fixed domain controller over LDAPS.
        endpoint: String,
        /// Operator-managed subtree containing eligible human accounts.
        people_dn: String,
        /// Dedicated PEM trust anchor.
        ca_file: PathBuf,
        /// Immutable identity of the connection's read-only search account.
        search_account_guid: Uuid,
        /// Mounted search password, separate from the OIDC client credential.
        search_password_file: PathBuf,
    },
    /// SP-initiated browser SSO.
    Saml {
        /// Exact upstream entity ID.
        entity_id: String,
        /// Signed identity provider metadata.
        metadata_file: PathBuf,
        /// Trust anchor for metadata signatures.
        certificate_file: PathBuf,
    },
}

impl Instance {
    fn validate_callbacks(&self) -> Result<(), DomainError> {
        let callback = endpoint(&self.redirect_uri, "https")?;
        if self.test_redirect_uri.is_none() {
            if self.signup_redirect_uri.is_some() || matches!(self.provider, Provider::AdDs { .. })
            {
                return Err(invalid());
            }
            return Ok(());
        }
        let expected = format!(
            "{}/iam/api/auth/{}/",
            callback.origin().ascii_serialization(),
            self.slug
        );
        if self.redirect_uri != format!("{expected}callback")
            || self
                .test_redirect_uri
                .as_deref()
                .is_some_and(|uri| uri != format!("{expected}test-callback"))
            || self
                .signup_redirect_uri
                .as_deref()
                .is_some_and(|uri| uri != format!("{expected}signup-callback"))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Config {
    /// # Errors
    /// Refuses missing or invalid settings before the listener starts.
    pub fn load() -> Result<Self, DomainError> {
        let path = env::var_os("WORK_CONNECT_CONFIG").ok_or_else(invalid)?;
        let input = fs::read_to_string(path).map_err(|_| invalid())?;
        let config: Self = toml::from_str(&input).map_err(|_| invalid())?;
        config.validate()?;
        Ok(config)
    }

    /// # Errors
    /// Reject ambiguous registrations, insecure destinations and empty catalogues.
    pub fn validate(&self) -> Result<(), DomainError> {
        // The SDK starts a second plaintext listener for a distinct nonzero HTTP port.
        if !self.server.tls_enabled || self.server.port != 0 {
            return Err(invalid());
        }
        let origin = endpoint(&self.origin, "https")?;
        if origin.origin().ascii_serialization() != self.origin || self.connections.is_empty() {
            return Err(invalid());
        }
        let mut slugs = HashSet::new();
        let mut clients = HashSet::new();
        let mut readers = HashSet::new();
        let mut passwords = HashSet::new();
        for item in &self.connections {
            item.validate_callbacks()?;
            if item.organization.is_nil()
                || !(1..=50).contains(&item.slug.len())
                || !item.slug.bytes().all(|b| b.is_ascii_lowercase())
                || !slugs.insert(&item.slug)
                || !(1..=128).contains(&item.client_id.len())
                || !item
                    .client_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || !clients.insert(&item.client_id)
            {
                return Err(invalid());
            }
            if let Provider::AdDs {
                search_account_guid,
                search_password_file,
                ca_file,
                people_dn,
                ..
            } = &item.provider
            {
                let scope = people_dn.to_ascii_lowercase();
                if search_account_guid.is_nil()
                    || !readers.insert(search_account_guid)
                    || search_password_file.as_os_str().is_empty()
                    || !passwords.insert(search_password_file)
                    || search_password_file == ca_file
                    || search_password_file == &self.database_url_file
                    || people_dn.len() > 2048
                    || people_dn.chars().any(char::is_control)
                    || !scope.starts_with("ou=")
                    || !scope.contains(",dc=")
                {
                    return Err(invalid());
                }
            }
            if let Provider::Ldap {
                endpoint: address,
                people_dn,
                ..
            }
            | Provider::AdDs {
                endpoint: address,
                people_dn,
                ..
            } = &item.provider
            {
                let url = endpoint(address, "ldaps")?;
                if !matches!(url.path(), "" | "/") || people_dn.trim().is_empty() {
                    return Err(invalid());
                }
            }
        }
        if self.connections.iter().any(|item| {
            passwords.contains(&item.client_secret_file)
                || passwords.contains(&item.signing_key_file)
        }) {
            return Err(invalid());
        }
        Ok(())
    }
}

fn endpoint(input: &str, scheme: &str) -> Result<Url, DomainError> {
    let url = Url::parse(input).map_err(|_| invalid())?;
    if url.scheme() != scheme
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != input && !(scheme == "https" && url.as_str() == format!("{input}/"))
    {
        return Err(invalid());
    }
    Ok(url)
}

fn invalid() -> DomainError {
    DomainError::InvalidInput {
        message: "Invalid WorkConnect configuration".into(),
    }
}

impl HasLoggingConfig for Config {
    fn logging_config(&self) -> &LoggingConfig {
        &self.logging
    }
    fn set_logging_config(&mut self, config: LoggingConfig) {
        self.logging = config;
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn ad_ds_is_explicit_scoped_and_keeps_exact_iam_callbacks() {
        let example = include_str!("../../config/example.toml");
        let ad = example.replace(
            "type = \"ldap\"",
            r#"type = "ad_ds"
search_account_guid = "10000000-0000-0000-0000-000000000001"
search_password_file = "directory-reader""#,
        );
        let missing_test: Config = toml::from_str(&ad).unwrap();
        assert!(missing_test.validate().is_err());
        let ad = ad.replace(
            "client_id = \"northwind\"",
            "client_id = \"northwind\"\ntest_redirect_uri = \"https://work.example.org/iam/api/auth/northwind/test-callback\"",
        );
        let mut config: Config = toml::from_str(&ad).unwrap();
        assert!(config.validate().is_ok());
        let item = &mut config.connections[0];
        item.signup_redirect_uri = Some(item.redirect_uri.replace("/callback", "/signup-callback"));
        assert!(config.validate().is_ok());
        config.connections[0].signup_redirect_uri =
            Some("https://other.invalid/iam/api/auth/northwind/signup-callback".into());
        assert!(config.validate().is_err());
        config.connections[0].signup_redirect_uri = None;
        config.connections[1].client_secret_file = "directory-reader".into();
        assert!(config.validate().is_err());
        for bad in [
            ad.replace("ldaps://", "ldap://"),
            ad.replace("ou=people,dc=example,dc=org", ""),
            ad.replace("northwind/callback", "elsewhere/callback"),
            ad.replace(
                "10000000-0000-0000-0000-000000000001",
                "00000000-0000-0000-0000-000000000000",
            ),
            ad.replace("directory-reader", ""),
            ad.replace("search_password_file", "password"),
            ad.replace("ad_ds", "ldap"),
        ] {
            assert!(toml::from_str::<Config>(&bad).map_or(true, |cfg| cfg.validate().is_err()));
        }
    }

    #[test]
    fn signup_requires_an_exact_ldap_registration_with_a_separate_test_callback() {
        let mut config: Config = toml::from_str(include_str!("../../config/example.toml")).unwrap();
        let base = "https://work.example.org/iam/api/auth/northwind";
        let signup = format!("{base}/signup-callback");
        config.connections[0].signup_redirect_uri = Some(signup.clone());
        assert!(config.validate().is_err());
        config.connections[0].test_redirect_uri = Some(format!("{base}/test-callback"));
        assert!(config.validate().is_ok());
        for invalid in [
            signup.replace("work.example.org", "other.example.org"),
            signup.replace("https://", "https://user@"),
            signup.replace("northwind", "southwind"),
            format!("{base}/callback"),
            format!("{base}/test-callback"),
            format!("{signup}/"),
            format!("{signup}?extra=true"),
            format!("{signup}#fragment"),
        ] {
            config.connections[0].signup_redirect_uri = Some(invalid);
            assert!(config.validate().is_err());
        }
        config.connections[0].signup_redirect_uri = None;
        config.connections[1].signup_redirect_uri =
            Some(signup.replace("northwind", "northwindsso"));
        assert!(config.validate().is_err());
    }

    #[test]
    fn ldap_test_callback_is_exact_and_pinned_to_the_login_authority() {
        let mut config: Config = toml::from_str(include_str!("../../config/example.toml")).unwrap();
        let expected = "https://work.example.org/iam/api/auth/northwind/test-callback";
        config.connections[0].test_redirect_uri = Some(expected.into());
        assert!(config.validate().is_ok());
        for invalid in [
            expected.replace("work.example.org", "other.example.org"),
            expected.replace("northwind", "southwind"),
            expected.replace("test-callback", "callback"),
            format!("{expected}?extra=true"),
        ] {
            config.connections[0].test_redirect_uri = Some(invalid);
            assert!(config.validate().is_err());
        }
        config.connections[0].test_redirect_uri = None;
        config.connections[1].test_redirect_uri =
            Some(expected.replace("northwind", "northwindsso"));
        assert!(config.validate().is_ok());
    }

    #[test]
    fn saml_enterprise_callbacks_require_the_exact_origin_slug_and_intent() {
        let mut config: Config = toml::from_str(include_str!("../../config/example.toml")).unwrap();
        let base = "https://work.example.org/iam/api/auth/northwindsso";
        config.connections[1].test_redirect_uri = Some(format!("{base}/test-callback"));
        config.connections[1].signup_redirect_uri = Some(format!("{base}/signup-callback"));
        assert!(config.validate().is_ok());
        for invalid in [
            format!("{base}/callback"),
            format!("{base}/signup-callback"),
            format!("{base}/test-callback?other=1"),
            format!(
                "{}/test-callback",
                base.replace("northwindsso", "northwind")
            ),
            format!("{}/test-callback", base.replace("work.", "another.")),
        ] {
            config.connections[1].test_redirect_uri = Some(invalid);
            assert!(config.validate().is_err());
        }
    }

    #[test]
    fn reject_ambiguous_or_untrusted_catalogues_before_io() -> Result<(), Box<dyn std::error::Error>>
    {
        let example = include_str!("../../config/example.toml");
        toml::from_str::<Config>(example)?.validate()?;
        for invalid in [
            example.replace("tls_enabled = true", "tls_enabled = false"),
            example.replace("port = 0", "port = 8080"),
            example.replace("northwindsso", "northwind"),
            example.replace("ldaps://", "ldap://"),
            example.replace("https://work.", "http://work."),
            example.replace("northwind/callback", "northwind/callback#fragment"),
            example.replace("northwind", "North/wind"),
            example.replace("type = \"ldap\"", "type = \"ldap\"\nunknown = true"),
        ] {
            assert!(
                !toml::from_str::<Config>(&invalid).is_ok_and(|config| config.validate().is_ok())
            );
        }
        Ok(())
    }
}
