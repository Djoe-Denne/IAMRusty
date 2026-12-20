use super::transit::{DataKey, Transit};
use aws_lc_rs::{
    aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM},
    rand,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use hive_domain::port::custody::{Fault, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

/// A wrapped random challenge detects replacement of a key at an unchanged
/// provider path. Neither a provider name nor a version proves continuity.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub reference: Uuid,
    pub fingerprint: [u8; 32],
    pub version: i32,
    probe: String,
    digest: [u8; 32],
}

pub(super) struct Record {
    pub scope: Scope,
    pub id: Uuid,
    pub reference: Uuid,
    pub version: i32,
    pub wrapped: String,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

fn generate() -> Result<DataKey, Fault> {
    let mut key = Zeroizing::new([0; 32]);
    rand::fill(key.as_mut()).map_err(|_| Fault::Unavailable)?;
    Ok(key)
}

fn probe_context(org: Uuid, provider: &Transit) -> String {
    let digest = Sha256::new()
        .chain_update(b"oodhive/custody/probe/v1")
        .chain_update(org.as_bytes())
        .chain_update(provider.reference.as_bytes())
        .chain_update(provider.fingerprint)
        .finalize();
    STANDARD.encode(digest)
}

impl Binding {
    pub async fn verify(org: Uuid, provider: &Transit, version: i32) -> Result<Self, Fault> {
        let context = probe_context(org, provider);
        let key = generate()?;
        let probe = provider.wrap(&key, &context, version).await?;
        let recovered = provider.unwrap(&probe, &context, version).await?;
        if !bool::from(key.ct_eq(&*recovered)) {
            return Err(Fault::Integrity);
        }
        Ok(Self {
            reference: provider.reference,
            fingerprint: provider.fingerprint,
            version,
            probe,
            digest: Sha256::digest(key.as_ref()).into(),
        })
    }

    pub async fn continuity(&self, org: Uuid, provider: &Transit) -> Result<(), Fault> {
        if self.reference != provider.reference || self.fingerprint != provider.fingerprint {
            return Err(Fault::Ineligible);
        }
        let key = provider
            .unwrap(&self.probe, &probe_context(org, provider), self.version)
            .await?;
        let digest: [u8; 32] = Sha256::digest(key.as_ref()).into();
        if !bool::from(self.digest.ct_eq(&digest)) {
            return Err(Fault::Integrity);
        }
        Ok(())
    }
}

// Fixed protocol label and UUIDs, a big-endian revision and the stable purpose
// name. Wrapping version can change independently of the payload.
fn aad(scope: Scope, record: Uuid, reference: Uuid) -> Result<[u8; 32], Fault> {
    if !scope.valid() || record.is_nil() || reference.is_nil() {
        return Err(Fault::Integrity);
    }
    let purpose = serde_json::to_vec(&scope.purpose).map_err(|_| Fault::Integrity)?;
    Ok(Sha256::new()
        .chain_update(b"oodhive/custody/aes256gcm/v1")
        .chain_update(scope.organization.as_bytes())
        .chain_update(scope.object.as_bytes())
        .chain_update(record.as_bytes())
        .chain_update(reference.as_bytes())
        .chain_update(scope.revision.to_be_bytes())
        .chain_update(purpose)
        .finalize()
        .into())
}

fn cipher(key: &DataKey) -> Result<RandomizedNonceKey, Fault> {
    RandomizedNonceKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| Fault::Integrity)
}

impl Record {
    pub async fn seal(
        scope: Scope,
        clear: &[u8],
        provider: &Transit,
        binding: &Binding,
    ) -> Result<Self, Fault> {
        Self::seal_record(scope, Uuid::new_v4(), clear, provider, binding).await
    }

    pub async fn seal_record(
        scope: Scope,
        id: Uuid,
        clear: &[u8],
        provider: &Transit,
        binding: &Binding,
    ) -> Result<Self, Fault> {
        if !(1..=65536).contains(&clear.len()) {
            return Err(Fault::Limit);
        }
        let associated = aad(scope, id, binding.reference)?;
        let context = STANDARD.encode(associated);
        let key = generate()?;
        let wrapped = provider.wrap(&key, &context, binding.version).await?;
        let recovered = provider.unwrap(&wrapped, &context, binding.version).await?;
        if !bool::from(key.ct_eq(&*recovered)) {
            return Err(Fault::Integrity);
        }
        let mut ciphertext = Zeroizing::new(Vec::with_capacity(clear.len() + 16));
        ciphertext.extend_from_slice(clear);
        let nonce = cipher(&key)?
            .seal_in_place_append_tag(Aad::from(associated), &mut *ciphertext)
            .map_err(|_| Fault::Integrity)?;
        Ok(Self {
            scope,
            id,
            reference: binding.reference,
            version: binding.version,
            wrapped,
            nonce: nonce.as_ref().to_vec(),
            ciphertext: std::mem::take(&mut *ciphertext),
        })
    }

    pub async fn open(&self, provider: &Transit) -> Result<Zeroizing<Vec<u8>>, Fault> {
        if self.reference != provider.reference {
            return Err(Fault::Integrity);
        }
        let associated = aad(self.scope, self.id, self.reference)?;
        let context = STANDARD.encode(associated);
        let key = provider
            .unwrap(&self.wrapped, &context, self.version)
            .await?;
        self.authenticate(&key, associated)
    }

    fn authenticate(
        &self,
        key: &DataKey,
        associated: [u8; 32],
    ) -> Result<Zeroizing<Vec<u8>>, Fault> {
        let nonce = Nonce::try_assume_unique_for_key(&self.nonce).map_err(|_| Fault::Integrity)?;
        let mut clear = Zeroizing::new(self.ciphertext.clone());
        let size = cipher(key)?
            .open_in_place(nonce, Aad::from(associated), &mut clear)
            .map_err(|_| Fault::Integrity)?
            .len();
        clear.truncate(size);
        Ok(clear)
    }

    pub async fn rewrap(&self, provider: &Transit, version: i32) -> Result<String, Fault> {
        if self.reference != provider.reference || self.version >= version {
            return Err(Fault::Conflict);
        }
        let associated = aad(self.scope, self.id, self.reference)?;
        let context = STANDARD.encode(associated);
        let old = provider
            .unwrap(&self.wrapped, &context, self.version)
            .await?;
        drop(self.authenticate(&old, associated)?);
        let wrapped = provider.rewrap(&self.wrapped, &context, version).await?;
        let new = provider.unwrap(&wrapped, &context, version).await?;
        if !bool::from(old.ct_eq(&*new)) {
            return Err(Fault::Integrity);
        }
        Ok(wrapped)
    }
}
