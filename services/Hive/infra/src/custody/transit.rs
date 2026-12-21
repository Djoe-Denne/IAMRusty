//! `OpenBao` Transit 2.6. A restricted identity may read metadata and use one
//! pre-existing derived key. Key creation, rotation and destruction stay external.
use crate::iam::directory_enrollment::read_local_file;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use hive_configuration::custody::TransitProfile;
use hive_domain::port::custody::{Fault, Mode};
use reqwest::{header::HeaderValue, Client, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use tenant_vault::TenantAuthority;
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) use tenant_vault::DataKey;

pub(super) struct Transit {
    pub reference: Uuid,
    pub fingerprint: [u8; 32],
    mode: Mode,
    organization: Option<Uuid>,
    origin: Url,
    key: String,
    client: Option<Client>,
    token_file: String,
}

pub(super) struct Registry(Vec<Transit>);

/// A service-admitted immutable scope plus its selected key. The record
/// loader matches persisted fields to the admitted resource before use.
/// Transit still requires a live unwrap; it does not implement `CacheAuthority`.
pub(super) struct RecordOwner<'a> {
    pub provider: &'a Transit,
    pub registered_owner: Uuid,
    pub reference: Uuid,
    pub version: i32,
}

impl TenantAuthority for RecordOwner<'_> {
    fn current_owner(&self) -> Option<Uuid> {
        if self.reference != self.provider.reference || self.version <= 0 {
            return None;
        }
        match (self.provider.mode, self.provider.organization) {
            (Mode::Shared, None) => Some(self.registered_owner),
            (Mode::Enterprise | Mode::Dedicated, Some(owner)) if owner == self.registered_owner => {
                Some(owner)
            }
            _ => None,
        }
    }
}

impl Registry {
    pub fn new(profiles: &[TransitProfile]) -> Result<Self, Fault> {
        let mut keys = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut tokens = BTreeSet::new();
        let mut entries = Vec::new();
        for profile in profiles {
            let entry = Transit::new(profile)?;
            if !keys.insert(entry.fingerprint)
                || !ids.insert(entry.reference)
                || !tokens.insert(&profile.token_file)
            {
                return Err(Fault::Ineligible);
            }
            entries.push(entry);
        }
        Ok(Self(entries))
    }

    pub fn select(
        &self,
        org: Uuid,
        mode: Mode,
        reference: Option<Uuid>,
    ) -> Result<&Transit, Fault> {
        if org.is_nil() || (mode == Mode::Enterprise && reference.is_none()) {
            return Err(Fault::Ineligible);
        }
        let mut matches = self.0.iter().filter(|entry| {
            entry.mode == mode
                && entry.organization == (mode != Mode::Shared).then_some(org)
                && reference.is_none_or(|id| id == entry.reference)
        });
        let selected = matches.next().ok_or(Fault::Ineligible)?;
        if matches.next().is_some() {
            return Err(Fault::Ineligible);
        }
        Ok(selected)
    }
}

fn id(value: &str) -> Result<Uuid, Fault> {
    Uuid::parse_str(value)
        .ok()
        .filter(|v| !v.is_nil() && v.to_string() == value)
        .ok_or(Fault::Ineligible)
}

fn client(profile: &TransitProfile) -> Option<Client> {
    let bytes = read_local_file(&profile.ca_file, 65_536).ok()?;
    transit_transport::client(&profile.tls_group, &bytes)
}

#[derive(Deserialize)]
struct Response<T> {
    data: T,
}

#[derive(Deserialize)]
struct Administration {
    exportable: bool,
    allow_plaintext_backup: bool,
    deletion_allowed: bool,
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    derived: bool,
    #[serde(flatten)]
    administration: Administration,
    convergent_encryption: bool,
    imported_key: bool,
    pub latest_version: i32,
    pub min_available_version: i32,
    min_decryption_version: i32,
    min_encryption_version: i32,
}

impl Metadata {
    fn eligible(&self, name: &str) -> bool {
        self.name == name
            && self.kind == "aes256-gcm96"
            && self.derived
            && !self.administration.exportable
            && !self.administration.allow_plaintext_backup
            && !self.convergent_encryption
            && !self.administration.deletion_allowed
            && !self.imported_key
            && self.latest_version > 0
            && (0..=self.latest_version).contains(&self.min_decryption_version)
            && (0..=self.min_decryption_version).contains(&self.min_available_version)
            && (0..=self.latest_version).contains(&self.min_encryption_version)
    }

    pub const fn require(&self, version: i32, writing: bool) -> Result<(), Fault> {
        if version <= 0 || version > self.latest_version {
            return Err(Fault::Integrity);
        }
        if version < self.min_available_version {
            return Err(Fault::Lost);
        }
        if version < self.min_decryption_version
            || (writing && version < self.min_encryption_version)
        {
            return Err(Fault::Refused);
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Encrypt<'a> {
    key_version: i32,
    context: &'a str,
    plaintext: &'a str,
}

#[derive(Deserialize)]
struct Wrapped {
    ciphertext: String,
}

#[derive(Deserialize)]
struct Unwrapped {
    plaintext: String,
}

fn check_wrapped(value: &str, version: i32) -> Result<(), Fault> {
    let encoded = value
        .strip_prefix(&format!("vault:v{version}:"))
        .or_else(|| value.strip_prefix(&format!("bao:v{version}:")))
        .ok_or(Fault::Integrity)?;
    if encoded.len() > 256
        || STANDARD
            .decode(encoded)
            .map_err(|_| Fault::Integrity)?
            .len()
            != 60
    {
        return Err(Fault::Integrity);
    }
    Ok(())
}

impl Transit {
    fn new(profile: &TransitProfile) -> Result<Self, Fault> {
        let origin = Url::parse(&profile.origin).map_err(|_| Fault::Ineligible)?;
        let mode = match profile.mode.as_str() {
            "shared" => Mode::Shared,
            "dedicated" => Mode::Dedicated,
            "enterprise" => Mode::Enterprise,
            _ => return Err(Fault::Ineligible),
        };
        let organization = profile.organization.as_deref().map(id).transpose()?;
        if origin.scheme() != "https"
            || profile.tls_group != transit_transport::BASELINE
            || !origin.has_host()
            || origin.origin().ascii_serialization() != profile.origin
            || profile.key.is_empty()
            || profile.key.len() > 96
            || !profile
                .key
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || organization.is_none() != (mode == Mode::Shared)
            || profile.ca_file.is_empty()
            || profile.token_file.is_empty()
            || profile.ca_file == profile.token_file
        {
            return Err(Fault::Ineligible);
        }
        let fingerprint = Sha256::digest(format!("{origin}v1/transit/keys/{}", profile.key)).into();
        Ok(Self {
            reference: id(&profile.reference)?,
            fingerprint,
            mode,
            organization,
            origin,
            key: profile.key.clone(),
            client: client(profile),
            token_file: profile.token_file.clone(),
        })
    }

    async fn token(&self) -> Result<HeaderValue, Fault> {
        let path = self.token_file.clone();
        tokio::task::spawn_blocking(move || {
            let raw = Zeroizing::new(read_local_file(&path, 2048).map_err(|_| Fault::Unavailable)?);
            let text = std::str::from_utf8(&raw)
                .map_err(|_| Fault::Ineligible)?
                .trim_end_matches(['\r', '\n']);
            if !(24..=2048).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(Fault::Ineligible);
            }
            let mut value = HeaderValue::from_str(text).map_err(|_| Fault::Ineligible)?;
            value.set_sensitive(true);
            Ok(value)
        })
        .await
        .map_err(|_| Fault::Unavailable)?
    }

    async fn call<T: DeserializeOwned + Send>(
        &self,
        action: &str,
        payload: Option<&(impl Serialize + Sync)>,
    ) -> Result<T, Fault> {
        let mut endpoint = self.origin.clone();
        endpoint.set_path(&format!("/v1/transit/{action}/{}", self.key));
        let client = self.client.as_ref().ok_or(Fault::Unavailable)?;
        let request = match payload {
            Some(body) => client.post(endpoint).json(body),
            None => client.get(endpoint),
        };
        let mut response = request
            .header("X-Vault-Token", self.token().await?)
            .send()
            .await
            .map_err(|_| Fault::Unavailable)?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN
            | StatusCode::NOT_FOUND
            | StatusCode::BAD_REQUEST => return Err(Fault::Refused),
            _ => return Err(Fault::Unavailable),
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await.map_err(|_| Fault::Unavailable)? {
            if bytes.len().saturating_add(chunk.len()) > 65536 {
                return Err(Fault::Integrity);
            }
            bytes.extend_from_slice(&chunk);
        }
        let reply: Response<T> = serde_json::from_slice(&bytes).map_err(|_| Fault::Integrity)?;
        Ok(reply.data)
    }

    pub async fn metadata(&self) -> Result<Metadata, Fault> {
        let meta: Metadata = self.call("keys", None::<&()>).await?;
        if !meta.eligible(&self.key) {
            return Err(Fault::Ineligible);
        }
        Ok(meta)
    }

    pub async fn wrap(&self, key: &DataKey, context: &str, version: i32) -> Result<String, Fault> {
        let encoded = Zeroizing::new(STANDARD.encode(key.as_ref()));
        let wrapped: Wrapped = self
            .call(
                "encrypt",
                Some(&Encrypt {
                    key_version: version,
                    context,
                    plaintext: encoded.as_str(),
                }),
            )
            .await?;
        check_wrapped(&wrapped.ciphertext, version)?;
        Ok(wrapped.ciphertext)
    }

    pub async fn unwrap(
        &self,
        wrapped: &str,
        context: &str,
        version: i32,
    ) -> Result<DataKey, Fault> {
        check_wrapped(wrapped, version)?;
        let payload = serde_json::json!({"context":context,"ciphertext":wrapped});
        let reply: Unwrapped = self.call("decrypt", Some(&payload)).await?;
        let encoded = Zeroizing::new(reply.plaintext);
        let mut key = Zeroizing::new([0; 32]);
        if STANDARD
            .decode_slice(encoded.as_bytes(), key.as_mut())
            .map_err(|_| Fault::Integrity)?
            != 32
        {
            return Err(Fault::Integrity);
        }
        Ok(key)
    }

    pub async fn rewrap(
        &self,
        wrapped: &str,
        context: &str,
        version: i32,
    ) -> Result<String, Fault> {
        let payload =
            serde_json::json!({"context":context,"ciphertext":wrapped,"key_version":version});
        let reply: Wrapped = self.call("rewrap", Some(&payload)).await?;
        check_wrapped(&reply.ciphertext, version)?;
        Ok(reply.ciphertext)
    }
}
