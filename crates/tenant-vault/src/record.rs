//! The immutable v1 record protocol. Rewrapping can advance the key version
//! without rewriting the payload or changing the Transit derivation context.
use crate::{TenantAuthority, VaultError, VerifiedTenantCap};
use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_CLEAR: usize = 65_536;
const TAG_LEN: usize = 16;

/// One AES-256 data key. Retain the zeroizing wrapper through the last use.
pub type DataKey = Zeroizing<[u8; 32]>;

/// Immutable record identity resolved by the owning service.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct RecordId<'a> {
    /// Actual owner of the resource.
    pub organization: Uuid,
    /// Stable service object identifier.
    pub object: Uuid,
    /// Independent immutable record identifier.
    pub record: Uuid,
    /// Registered key reference, stable across versions.
    pub reference: Uuid,
    /// Immutable content revision.
    pub revision: i64,
    /// Stable, lower-case service purpose name, without JSON quotes.
    pub purpose: &'a str,
}

/// Ciphertext including the authentication tag and the library-generated nonce.
pub struct Sealed {
    /// Unique nonce returned by the AEAD implementation.
    pub nonce: Vec<u8>,
    /// Encrypted record followed by its authentication tag.
    pub ciphertext: Vec<u8>,
}

/// One use of a validated record context. There is no constructor from raw AAD.
#[must_use]
pub struct BoundRecord<A> {
    cap: VerifiedTenantCap<A>,
    context: [u8; 32],
}

impl<A> VerifiedTenantCap<A> {
    /// Validate organization ownership and immutable record identity fields
    /// before deriving the authenticated `AAD` context.
    ///
    /// # Errors
    /// Rejects foreign ownership (`Denied`) and nil or malformed fields (`Integrity`).
    pub fn validate_record(&self, id: &RecordId<'_>) -> Result<(), VaultError> {
        if self.organization != id.organization {
            return Err(VaultError::Denied);
        }
        if id.object.is_nil()
            || id.record.is_nil()
            || id.reference.is_nil()
            || id.revision < 0
            || !(1..=64).contains(&id.purpose.len())
            || !id
                .purpose
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c == b'_' || c.is_ascii_digit())
        {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
}

impl<A: TenantAuthority> VerifiedTenantCap<A> {
    /// Bind this organization to the exact v1 record and wrapping context.
    ///
    /// # Errors
    /// Rejects foreign ownership, absent identifiers and malformed fields.
    pub fn bind(self, id: RecordId<'_>) -> Result<BoundRecord<A>, VaultError> {
        self.validate_record(&id)?;
        let purpose = serde_json::to_vec(id.purpose).map_err(|_| VaultError::Integrity)?;
        let context = Sha256::new()
            .chain_update(b"oodhive/custody/aes256gcm/v1")
            .chain_update(self.organization.as_bytes())
            .chain_update(id.object.as_bytes())
            .chain_update(id.record.as_bytes())
            .chain_update(id.reference.as_bytes())
            .chain_update(id.revision.to_be_bytes())
            .chain_update(purpose)
            .finalize()
            .into();
        Ok(BoundRecord { cap: self, context })
    }
}

fn cipher(key: &DataKey) -> Result<RandomizedNonceKey, VaultError> {
    RandomizedNonceKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| VaultError::Integrity)
}

impl<A> BoundRecord<A> {
    /// Opaque provider context. The same bytes authenticate the payload.
    #[must_use]
    pub const fn context(&self) -> &[u8; 32] {
        &self.context
    }

    pub(crate) const fn organization(&self) -> Uuid {
        self.cap.organization
    }

    /// Seal one immutable record with a fresh, provider-verified DEK.
    ///
    /// # Errors
    /// Rejects invalid payload sizes and AEAD failures.
    pub fn seal(self, key: &DataKey, clear: &[u8]) -> Result<Sealed, VaultError> {
        if !(1..=MAX_CLEAR).contains(&clear.len()) {
            return Err(VaultError::Limit);
        }
        let mut ciphertext = Zeroizing::new(Vec::with_capacity(clear.len() + TAG_LEN));
        ciphertext.extend_from_slice(clear);
        let nonce = cipher(key)?
            .seal_in_place_append_tag(Aad::from(self.context), &mut *ciphertext)
            .map_err(|_| VaultError::Integrity)?;
        Ok(Sealed {
            nonce: nonce.as_ref().to_vec(),
            ciphertext: std::mem::take(&mut *ciphertext),
        })
    }

    /// Authenticate and open one immutable record. The caller retains its
    /// service's release fence and must discard results if that fence fails.
    ///
    /// # Errors
    /// Rejects invalid sizes, nonces and authentication failures.
    pub fn open(
        self,
        key: &DataKey,
        nonce: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        if !(TAG_LEN + 1..=MAX_CLEAR + TAG_LEN).contains(&ciphertext.len()) {
            return Err(VaultError::Integrity);
        }
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| VaultError::Integrity)?;
        let mut clear = Zeroizing::new(ciphertext.to_vec());
        let size = cipher(key)?
            .open_in_place(nonce, Aad::from(self.context), &mut clear)
            .map_err(|_| VaultError::Integrity)?
            .len();
        clear.truncate(size);
        Ok(clear)
    }
}
