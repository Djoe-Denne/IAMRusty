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
    /// Dedicated, exact IAM Test callback for LDAP registrations.
    pub test_redirect_uri: Option<String>,
    /// Dedicated IAM Signup callback for LDAP registrations that also support Test.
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
        for item in &self.connections {
            let callback = endpoint(&item.redirect_uri, "https")?;
            if let Some(test_uri) = item.test_redirect_uri.as_deref() {
                let expected = format!(
                    "{}/iam/api/auth/{}/",
                    callback.origin().ascii_serialization(),
                    item.slug
                );
                if !matches!(item.provider, Provider::Ldap { .. })
                    || item.redirect_uri != format!("{expected}callback")
                    || test_uri != format!("{expected}test-callback")
                    || item
                        .signup_redirect_uri
                        .as_deref()
                        .is_some_and(|uri| uri != format!("{expected}signup-callback"))
                {
                    return Err(invalid());
                }
            } else if item.signup_redirect_uri.is_some() {
                return Err(invalid());
            }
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
            if let Provider::Ldap {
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
        assert!(config.validate().is_err());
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
