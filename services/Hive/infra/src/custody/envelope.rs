use super::transit::{DataKey, RecordOwner, Transit};
use aws_lc_rs::rand;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use hive_domain::port::custody::{Fault, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tenant_vault::{BoundRecord, RecordId, VerifiedTenantCap};
use uuid::Uuid;
use zeroize::Zeroizing;

/// A wrapped random challenge detects replacement of a key at an unchanged
/// provider path. Neither a provider name nor a version proves continuity.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    // Supplied by the scoped writer, never by the stored policy JSON.
    #[serde(skip)]
    pub registered_owner: Uuid,
    pub reference: Uuid,
    pub fingerprint: [u8; 32],
    pub version: i32,
    probe: String,
    digest: [u8; 32],
}

pub(super) struct Record {
    // Preserve the trusted owner separately from the returned record fields.
    pub registered_owner: Uuid,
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
            registered_owner: org,
            reference: provider.reference,
            fingerprint: provider.fingerprint,
            version,
            probe,
            digest: Sha256::digest(key.as_ref()).into(),
        })
    }

    pub async fn continuity(&self, org: Uuid, provider: &Transit) -> Result<(), Fault> {
        if self.registered_owner != org
            || self.reference != provider.reference
            || self.fingerprint != provider.fingerprint
        {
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

fn bind(
    provider: &Transit,
    registered_owner: Uuid,
    scope: Scope,
    record: Uuid,
    reference: Uuid,
    version: i32,
) -> Result<BoundRecord<RecordOwner<'_>>, Fault> {
    let owner = RecordOwner {
        provider,
        registered_owner,
        reference,
        version,
    };
    let purpose = serde_json::to_value(scope.purpose).map_err(|_| Fault::Integrity)?;
    VerifiedTenantCap::verify(&owner, scope.organization)
        .map_err(|_| Fault::Integrity)?
        .bind(RecordId {
            organization: scope.organization,
            object: scope.object,
            purpose: purpose.as_str().ok_or(Fault::Integrity)?,
            revision: scope.revision,
            record,
            reference,
        })
        .map_err(|_| Fault::Integrity)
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
        if binding.fingerprint != provider.fingerprint {
            return Err(Fault::Integrity);
        }
        let bound = bind(
            provider,
            binding.registered_owner,
            scope,
            id,
            binding.reference,
            binding.version,
        )?;
        let context = STANDARD.encode(bound.context());
        let key = generate()?;
        let wrapped = provider.wrap(&key, &context, binding.version).await?;
        let recovered = provider.unwrap(&wrapped, &context, binding.version).await?;
        if !bool::from(key.ct_eq(&*recovered)) {
            return Err(Fault::Integrity);
        }
        let sealed = bound.seal(&key, clear).map_err(|_| Fault::Integrity)?;
        Ok(Self {
            registered_owner: binding.registered_owner,
            scope,
            id,
            reference: binding.reference,
            version: binding.version,
            wrapped,
            nonce: sealed.nonce,
            ciphertext: sealed.ciphertext,
        })
    }

    fn binding<'a>(&self, provider: &'a Transit) -> Result<BoundRecord<RecordOwner<'a>>, Fault> {
        bind(
            provider,
            self.registered_owner,
            self.scope,
            self.id,
            self.reference,
            self.version,
        )
    }

    pub async fn open(&self, provider: &Transit) -> Result<Zeroizing<Vec<u8>>, Fault> {
        let bound = self.binding(provider)?;
        let context = STANDARD.encode(bound.context());
        let key = provider
            .unwrap(&self.wrapped, &context, self.version)
            .await?;
        bound
            .open(&key, &self.nonce, &self.ciphertext)
            .map_err(|_| Fault::Integrity)
    }

    pub async fn rewrap(&self, provider: &Transit, version: i32) -> Result<String, Fault> {
        if self.reference != provider.reference || self.version >= version {
            return Err(Fault::Conflict);
        }
        let bound = self.binding(provider)?;
        let context = STANDARD.encode(bound.context());
        let old = provider
            .unwrap(&self.wrapped, &context, self.version)
            .await?;
        drop(
            bound
                .open(&old, &self.nonce, &self.ciphertext)
                .map_err(|_| Fault::Integrity)?,
        );
        let wrapped = provider.rewrap(&self.wrapped, &context, version).await?;
        let new = provider.unwrap(&wrapped, &context, version).await?;
        if !bool::from(old.ct_eq(&*new)) {
            return Err(Fault::Integrity);
        }
        Ok(wrapped)
    }
}
