use std::collections::{BTreeMap, HashMap, HashSet};

use iam_configuration::{
    security::validate_connector_url, AppConfig, SecurityMode, WorkConnectionConfig, WorkProtocol,
};
use iam_domain::entity::{
    provider::Provider,
    work_connection::{ApprovedSlot, Refusal, Registration},
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{RegistrationChoice, WorkConnectionTarget};

struct Slot {
    registration: Registration,
    provider: Provider,
    protocol: WorkProtocol,
    signup: bool,
    default_version: u64,
    versions: BTreeMap<u64, [u8; 32]>,
}

/// Built once, before serving. Only fixed identities and material digests
/// survive validation; a command cannot select an endpoint or reload a client.
#[derive(Default)]
pub struct WorkConnectionCatalogue {
    slots: BTreeMap<Uuid, Slot>,
    by_organization: HashMap<Uuid, BTreeMap<Uuid, Registration>>,
}

impl WorkConnectionCatalogue {
    pub(super) fn signup_available(&self, organization: Uuid, connection: Uuid) -> bool {
        self.approved(organization)
            .and_then(|entries| entries.get(&connection))
            .and_then(|entry| self.slots.get(&entry.registration_id))
            .is_some_and(|slot| slot.signup)
    }

    /// Only directory slots with the exact additional callback support Signup.
    #[must_use]
    pub fn signup_provider(&self, provider: &Provider) -> bool {
        self.slots
            .values()
            .any(|slot| slot.signup && slot.provider == *provider)
    }

    #[must_use]
    pub fn directory_provider(&self, provider: &Provider) -> bool {
        self.slots
            .values()
            .any(|slot| slot.protocol.is_directory() && slot.provider == *provider)
    }

    /// Select the approved authority under the organization found by the writer.
    ///
    /// # Errors
    /// Rejects an unregistered or foreign connection.
    pub fn browser_slot(
        &self,
        organization: Uuid,
        connection: Uuid,
    ) -> Result<(ApprovedSlot<'_>, &Provider), Refusal> {
        let approved = self.resolve(organization, WorkConnectionTarget::Connection(connection))?;
        let slot = &self.slots[&approved.registration.registration_id];
        if !slot.protocol.is_directory() {
            return Err(Refusal::WrongRegistration);
        }
        let provider = &slot.provider;
        Ok((approved, provider))
    }

    /// # Errors
    /// Rejects the entire catalogue on an incomplete or conflicting binding.
    pub fn from_config(config: &AppConfig) -> Result<Self, Refusal> {
        let mut catalogue = Self::default();
        if config.work_connections.is_empty() {
            return Ok(catalogue);
        }
        config
            .idp
            .validate()
            .map_err(|_| Refusal::InvalidConfiguration)?;
        let mut connections = HashSet::new();
        let mut authorities = HashSet::new();
        let mut slugs = HashSet::new();
        let mut issuers = HashSet::new();
        for entry in &config.work_connections {
            let signup = validate_connector(config, entry)?;
            if entry.organization_id.is_nil()
                || entry.registration_id.is_nil()
                || entry.connection_id.is_nil()
                || entry.authority_id.is_nil()
                || !connections.insert(entry.connection_id)
                || !authorities.insert(entry.authority_id)
                || !slugs.insert(&entry.slug)
                || !issuers.insert(&entry.issuer)
                || catalogue.slots.contains_key(&entry.registration_id)
            {
                return Err(Refusal::WrongRegistration);
            }
            let slot = Slot::new(entry, signup)?;
            catalogue
                .by_organization
                .entry(entry.organization_id)
                .or_default()
                .insert(entry.connection_id, slot.registration);
            catalogue.slots.insert(entry.registration_id, slot);
        }
        Ok(catalogue)
    }

    pub(super) fn approved(&self, organization: Uuid) -> Option<&BTreeMap<Uuid, Registration>> {
        self.by_organization.get(&organization)
    }

    pub(super) fn browser_choices(&self, organization: Uuid) -> Vec<ApprovedSlot<'_>> {
        self.approved(organization)
            .into_iter()
            .flat_map(|entries| entries.keys())
            .filter_map(|&id| {
                self.browser_slot(organization, id)
                    .ok()
                    .map(|(slot, _)| slot)
            })
            .collect()
    }

    pub(super) fn choices(
        &self,
        approved: &BTreeMap<Uuid, Registration>,
        claimed: &HashSet<Uuid>,
    ) -> Vec<RegistrationChoice> {
        let mut choices: Vec<_> = approved
            .values()
            .filter(|r| !claimed.contains(&r.connection_id))
            .map(|r| {
                let slot = &self.slots[&r.registration_id];
                RegistrationChoice {
                    registration_id: r.registration_id,
                    protocol: slot.protocol,
                    default_version: slot.default_version,
                    configuration_versions: slot.versions.keys().copied().collect(),
                }
            })
            .collect();
        choices.sort_unstable_by_key(|r| r.registration_id);
        choices
    }

    pub(super) fn resolve(
        &self,
        organization: Uuid,
        target: WorkConnectionTarget,
    ) -> Result<ApprovedSlot<'_>, Refusal> {
        let registration_id = match target {
            WorkConnectionTarget::Registration(id) => id,
            WorkConnectionTarget::Connection(id) => {
                self.approved(organization)
                    .and_then(|index| index.get(&id))
                    .ok_or(Refusal::WrongRegistration)?
                    .registration_id
            }
        };
        let slot = self
            .slots
            .get(&registration_id)
            .ok_or(Refusal::WrongRegistration)?;
        let registration = slot.registration;
        if registration.organization_id != organization
            || self
                .approved(organization)
                .and_then(|index| index.get(&registration.connection_id))
                != Some(&registration)
        {
            return Err(Refusal::WrongRegistration);
        }
        Ok(ApprovedSlot {
            registration,
            default_version: slot.default_version,
            versions: &slot.versions,
        })
    }
}

impl Slot {
    fn new(entry: &WorkConnectionConfig, signup: bool) -> Result<Self, Refusal> {
        let mut versions = BTreeMap::new();
        for material in &entry.versions {
            if material.version == 0
                || i64::try_from(material.version).is_err()
                || material.approved_fingerprint == [0; 32]
                || material.approved_fingerprint != material.deployed_fingerprint
                || versions
                    .insert(material.version, material.approved_fingerprint)
                    .is_some()
            {
                return Err(Refusal::InvalidConfiguration);
            }
        }
        if !versions.contains_key(&entry.default_version) {
            return Err(Refusal::InvalidConfiguration);
        }
        let registration = Registration {
            organization_id: entry.organization_id,
            registration_id: entry.registration_id,
            connection_id: entry.connection_id,
            authority_id: entry.authority_id,
            authority_fingerprint: authority_fingerprint(entry),
            issuer_fingerprint: Sha256::digest(entry.issuer.as_bytes()).into(),
            slug_fingerprint: Sha256::digest(entry.slug.as_bytes()).into(),
        };
        Ok(Self {
            registration,
            provider: Provider::parse_slug(&entry.slug)
                .map_err(|_| Refusal::InvalidConfiguration)?,
            protocol: entry.protocol,
            signup,
            default_version: entry.default_version,
            versions,
        })
    }
}

fn authority_fingerprint(entry: &WorkConnectionConfig) -> [u8; 32] {
    let protocol = match entry.protocol {
        WorkProtocol::Ldap => "ldap",
        WorkProtocol::ActiveDirectory => "ad",
        WorkProtocol::Saml => "saml",
        WorkProtocol::Oidc => "oidc",
    };
    let mut hash = Sha256::new().chain_update(b"iam/work-connection/authority/v1\0");
    // Length framing retains exact case and field boundaries across deployments.
    for field in [
        protocol,
        &entry.slug,
        &entry.issuer,
        &entry.namespace,
        &entry.client_id,
    ] {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    hash.finalize().into()
}

fn https(value: &str) -> Result<url::Url, Refusal> {
    let url = validate_connector_url(value, SecurityMode::Verified)
        .map_err(|_| Refusal::InvalidConfiguration)?;
    if url.as_str() != value && url.as_str().strip_suffix('/') != Some(value) {
        return Err(Refusal::InvalidConfiguration);
    }
    Ok(url)
}

fn validate_connector(config: &AppConfig, entry: &WorkConnectionConfig) -> Result<bool, Refusal> {
    let slug = Provider::parse_slug(&entry.slug).map_err(|_| Refusal::InvalidConfiguration)?;
    let id = slug.as_str();
    if id != entry.slug || matches!(id, "github" | "gitlab") {
        return Err(Refusal::InvalidConfiguration);
    }
    for field in [&entry.namespace, &entry.client_id] {
        if field.is_empty() || field.trim() != field || field.chars().any(char::is_control) {
            return Err(Refusal::InvalidConfiguration);
        }
    }
    let connector = config
        .idp
        .connector(id)
        .ok_or(Refusal::InvalidConfiguration)?;
    let origin = https(&config.jwt.public_base_url)?;
    let issuer = https(&entry.issuer)?;
    let base = https(&connector.base_url)?;
    if origin.path() != "/"
        || issuer.as_str().trim_end_matches('/') == config.jwt.platform_issuer()
        || connector.id != id
        || !connector.pkce_supported
        || base.path() != format!("/oauth-connect/{id}")
    {
        return Err(Refusal::InvalidConfiguration);
    }
    let prefix = format!("{}iam/api/auth/{id}", origin.as_str());
    let directory = entry.protocol.is_directory();
    let callbacks: &[&str] = if directory && connector.redirect_uris.len() == 2 {
        &["callback", "test-callback"]
    } else {
        &["callback", "signup-callback", "test-callback"]
    };
    if connector.redirect_uris.len() != callbacks.len()
        || callbacks.iter().any(|suffix| {
            !connector
                .redirect_uris
                .contains(&format!("{prefix}/{suffix}"))
        })
    {
        return Err(Refusal::InvalidConfiguration);
    }
    Ok(directory && callbacks.len() == 3)
}
