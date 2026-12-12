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

use super::WorkConnectionTarget;

struct Slot {
    registration: Registration,
    default_version: u64,
    versions: BTreeMap<u64, [u8; 32]>,
}

/// Built once, before serving. Only fixed identities and material digests
/// survive validation; a command cannot select an endpoint or reload a client.
pub struct WorkConnectionCatalogue(HashMap<Uuid, Slot>);

impl WorkConnectionCatalogue {
    /// # Errors
    /// Rejects the entire catalogue on an incomplete or conflicting binding.
    pub fn from_config(config: &AppConfig) -> Result<Self, Refusal> {
        let mut slots = HashMap::new();
        if config.work_connections.is_empty() {
            return Ok(Self(slots));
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
            validate_connector(config, entry)?;
            if entry.organization_id.is_nil()
                || entry.registration_id.is_nil()
                || entry.connection_id.is_nil()
                || entry.authority_id.is_nil()
                || !connections.insert(entry.connection_id)
                || !authorities.insert(entry.authority_id)
                || !slugs.insert(&entry.slug)
                || !issuers.insert(&entry.issuer)
                || slots.contains_key(&entry.registration_id)
            {
                return Err(Refusal::WrongRegistration);
            }
            slots.insert(entry.registration_id, Slot::new(entry)?);
        }
        Ok(Self(slots))
    }

    pub(super) fn resolve(
        &self,
        target: WorkConnectionTarget,
    ) -> Result<ApprovedSlot<'_>, Refusal> {
        let slot = self
            .0
            .get(&target.registration_id)
            .ok_or(Refusal::WrongRegistration)?;
        if slot.registration.organization_id != target.organization_id
            || slot.registration.connection_id != target.connection_id
        {
            return Err(Refusal::WrongRegistration);
        }
        Ok(ApprovedSlot {
            registration: slot.registration,
            default_version: slot.default_version,
            versions: &slot.versions,
        })
    }
}

impl Slot {
    fn new(entry: &WorkConnectionConfig) -> Result<Self, Refusal> {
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
            default_version: entry.default_version,
            versions,
        })
    }
}

fn authority_fingerprint(entry: &WorkConnectionConfig) -> [u8; 32] {
    let protocol = match entry.protocol {
        WorkProtocol::Ldap => "ldap",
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

fn validate_connector(config: &AppConfig, entry: &WorkConnectionConfig) -> Result<(), Refusal> {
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
    let callbacks = ["callback", "signup-callback", "test-callback"];
    if connector.redirect_uris.len() != callbacks.len()
        || callbacks.iter().any(|suffix| {
            !connector
                .redirect_uris
                .contains(&format!("{prefix}/{suffix}"))
        })
    {
        return Err(Refusal::InvalidConfiguration);
    }
    Ok(())
}
