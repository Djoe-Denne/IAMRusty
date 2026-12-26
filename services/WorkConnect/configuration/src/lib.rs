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
    /// Dedicated private provisioning sources. They cannot establish a sign-in.
    #[serde(default)]
    pub scim: Vec<ScimSource>,
    /// Dedicated, independently sealed LDAP or AD DS sources.
    #[serde(default)]
    pub directory_exports: Vec<DirectoryExport>,
    /// Private Hive caller. In-process composition requires no HTTP credential.
    #[serde(default)]
    pub directory_peer: Option<DirectoryPeer>,
}

/// Private control-plane authentication, independent of SCIM push credentials.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryPeer {
    /// SHA-256 pin of the dedicated verified TLS client leaf.
    pub client_leaf_sha256: [u8; 32],
    /// Path to a separate workload token.
    pub token_file: PathBuf,
}

/// One immutable, independently verified provisioning-to-sign-in correlation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correlation {
    /// Immutable UUID of the source record.
    pub key: Uuid,
    /// Base64url SHA-256 of a verified work provider subject.
    pub subject_digest: String,
}

/// The selected IAM connection and an independent mapping for SCIM.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginBinding {
    /// Immutable connection in the same organization.
    pub connection: Uuid,
    /// Exact provider issuer, used for LDAP/AD subject derivation.
    pub issuer: String,
    /// Trusted operator assertions for SCIM. Never derived from the push body.
    #[serde(default)]
    pub correlations: Vec<Correlation>,
}

/// Immutable connection and trust policy for an independently sealed read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryExport {
    /// Authorized organization.
    pub organization: Uuid,
    /// Population ID bound at enrollment.
    pub population: Uuid,
    /// Approved source profile ID.
    pub source: Uuid,
    /// Scope fingerprint from the operator catalogue.
    pub fingerprint: [u8; 32],
    /// AD DS when true, `OpenLDAP` otherwise.
    pub active_directory: bool,
    /// Exact LDAPS URL, never browser-selected.
    pub endpoint: String,
    /// Approved search root.
    pub suffix: String,
    /// Read-only identity outside the population.
    pub reader_dn: String,
    /// Dedicated password file.
    pub password_file: PathBuf,
    /// Pinned private trust bundle.
    pub ca_file: PathBuf,
    /// Trusted manifest atomically replaced by the independent export producer.
    pub manifest_file: PathBuf,
    /// Optional explicit registration for user correlation.
    pub login: Option<LoginBinding>,
}

/// Operator-controlled workload registration. The writer must already have
/// the same active, administrator-confirmed binding.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScimSource {
    /// Owning organization.
    pub organization: Uuid,
    /// Managed population selected at enrollment.
    pub population: Uuid,
    /// Stable identity of the provisioner.
    pub source: Uuid,
    /// Approved scope digest.
    pub fingerprint: [u8; 32],
    /// Binding epoch to which this credential is restricted.
    pub epoch: u64,
    /// Expected active configuration version.
    pub config_revision: u64,
    /// Read-only secret mount dedicated to this provisioning credential.
    pub token_file: PathBuf,
    /// Optional overlap secret mount accepted during zero-downtime dual-token rotation.
    #[serde(default)]
    pub previous_token_file: Option<PathBuf>,
    /// Optional independent subject-to-person correlation.
    pub login: Option<LoginBinding>,
}

impl Config {
    fn validate_scim(&self) -> Result<(), DomainError> {
        let mut organizations = HashSet::new();
        let mut paths = HashSet::from([&self.database_url_file]);
        if self.scim.len() + self.directory_exports.len() > 128 {
            return Err(invalid());
        }
        if let Some(peer) = &self.directory_peer {
            if self.server.tls_client_ca_path.trim().is_empty()
                || !peer.token_file.is_absolute()
                || peer.client_leaf_sha256 == [0; 32]
                || !paths.insert(&peer.token_file)
            {
                return Err(invalid());
            }
        }
        for item in &self.directory_exports {
            let address = endpoint(&item.endpoint, "ldaps")?;
            if !matches!(address.path(), "" | "/")
                || item.organization.is_nil()
                || item.population.is_nil()
                || item.source.is_nil()
                || item.fingerprint == [0; 32]
                || !organizations.insert(item.organization)
                || !item.password_file.is_absolute()
                || !item.ca_file.is_absolute()
                || !item.manifest_file.is_absolute()
                || !paths.insert(&item.password_file)
                || item.password_file == item.ca_file
                || item.password_file == item.manifest_file
                || item.reader_dn == item.suffix
            {
                return Err(invalid());
            }
        }
        for item in &self.scim {
            if item.organization.is_nil()
                || item.population.is_nil()
                || item.source.is_nil()
                || item.epoch == 0
                || item.config_revision == 0
                || i64::try_from(item.epoch).is_err()
                || i64::try_from(item.config_revision).is_err()
                || item.fingerprint == [0; 32]
                || !item.token_file.is_absolute()
                || !organizations.insert(item.organization)
                || !paths.insert(&item.token_file)
                || item
                    .previous_token_file
                    .as_ref()
                    .is_some_and(|prev| !prev.is_absolute() || !paths.insert(prev))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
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

/// The pinned `NetBIOS` domain of a Samba AD controller. Only the operator
/// can select this profile, before any connection is opened.
#[derive(Deserialize)]
#[serde(try_from = "String")]
pub struct SambaDomain(String);

impl TryFrom<String> for SambaDomain {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 15
            || value.starts_with('-')
            || value.ends_with('-')
            || !value.bytes().any(|b| b.is_ascii_uppercase())
            || !value
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("invalid Samba NetBIOS domain");
        }
        Ok(Self(value))
    }
}

impl AsRef<str> for SambaDomain {
    fn as_ref(&self) -> &str {
        &self.0
    }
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
        /// Select Samba's GUID DN and authenticated session SID profile.
        /// Omission requires a SID-valued Who Am I response.
        samba_domain: Option<SambaDomain>,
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
        if origin.origin().ascii_serialization() != self.origin
            || (self.connections.is_empty()
                && self.scim.is_empty()
                && self.directory_exports.is_empty())
        {
            return Err(invalid());
        }
        self.validate_scim()?;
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
    fn samba_requires_an_explicit_unambiguous_ad_domain() {
        let ad = r#"type = "ad_ds"
endpoint = "ldaps://dc.example.org"
people_dn = "ou=people,dc=example,dc=org"
ca_file = "trust.pem"
search_account_guid = "10000000-0000-0000-0000-000000000001"
search_password_file = "reader""#;
        let parse = |value: &str| toml::from_str::<super::Provider>(value);
        assert!(parse(ad).is_ok());
        assert!(parse(&format!("{ad}\nsamba_domain = 'EXAMPLE-1'")).is_ok());
        for invalid in [
            "",
            "lowercase",
            "EXAMPLE.ORG",
            " DOMAIN",
            "NET\\USER",
            "123",
            "EXAMPLE-",
            "-EXAMPLE",
            "A234567890123456",
            "EXÄMPLE",
        ] {
            assert!(parse(&format!("{ad}\nsamba_domain = '{invalid}'")).is_err());
        }
        let ldap = include_str!("../../config/example.toml").replace(
            "type = \"ldap\"",
            "type = \"ldap\"\nsamba_domain = 'EXAMPLE'",
        );
        assert!(toml::from_str::<Config>(&ldap).is_err());
    }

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

    #[test]
    fn scim_previous_token_file_requires_distinct_absolute_path() {
        let mut config: Config = toml::from_str(include_str!("../../config/example.toml")).unwrap();
        let abs = |name: &str| {
            if cfg!(windows) {
                std::path::PathBuf::from(format!(r"C:\work-connect\{name}"))
            } else {
                std::path::PathBuf::from(format!("/run/work-connect/{name}"))
            }
        };
        let source = super::ScimSource {
            organization: uuid::Uuid::new_v4(),
            population: uuid::Uuid::new_v4(),
            source: uuid::Uuid::new_v4(),
            fingerprint: [7_u8; 32],
            epoch: 1,
            config_revision: 1,
            token_file: abs("scim-current.token"),
            previous_token_file: Some(abs("scim-prev.token")),
            login: None,
        };
        config.scim = vec![source];
        assert!(config.validate().is_ok());

        config.scim[0].previous_token_file = Some(std::path::PathBuf::from("relative.token"));
        assert!(config.validate().is_err());

        config.scim[0].previous_token_file = Some(abs("scim-current.token"));
        assert!(config.validate().is_err());
    }
}
