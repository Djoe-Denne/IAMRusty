//! Short-lived delivery of an opaque capability. Producers have a public key only.
//! The transport authenticates publishers; RFC 9180 base mode protects the payload.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Utc};
use hpke::{
    aead::ChaCha20Poly1305, kdf::HkdfSha256, kem::X25519HkdfSha256, Deserializable, Kem, OpModeS,
    Serializable,
};
use rand::{rngs::StdRng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(any(test, feature = "telegraph"))]
use std::{fs::File, io::Read, path::Path};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(feature = "migration")]
pub mod migration;

type Suite = X25519HkdfSha256;
const INFO: &[u8] = b"oodhive/telegraph/delivery/v1";
const VERSION: u8 = 1;
const DELIVERY_SECONDS: i64 = 15 * 60;
const MAX_SECRET_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("delivery envelope unavailable or invalid")]
pub struct DeliveryError;

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Invitation,
    SignUp,
    PasswordReset,
    ProfileVerification,
    AccountLifecycleChallenge,
}

/// Reconstruct these values from the actual event, including its transport IDs.
#[derive(Clone, Copy, Serialize)]
pub struct Binding<'a> {
    pub purpose: Purpose,
    pub event_id: Uuid,
    pub aggregate_id: Uuid,
    pub invitation_id: Option<Uuid>,
    pub recipient: &'a str,
    pub expires_at: DateTime<Utc>,
}

impl Binding<'_> {
    fn validate(&self) -> Result<(), DeliveryError> {
        if self.event_id.is_nil()
            || self.aggregate_id.is_nil()
            || self.invitation_id.is_some() != (self.purpose == Purpose::Invitation)
            || self.invitation_id.is_some_and(|id| id.is_nil())
            || self.recipient.len() > 320
            || self
                .recipient
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || !self.recipient.contains('@')
        {
            return Err(DeliveryError);
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    version: u8,
    key_id: String,
    issued_at: i64,
    not_after: i64,
    enc: String,
    ciphertext: String,
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Envelope")
            .field("version", &self.version)
            .field("not_after", &self.not_after)
            .finish_non_exhaustive()
    }
}

impl Envelope {
    fn aad(&self, binding: &Binding<'_>) -> Result<Vec<u8>, DeliveryError> {
        binding.validate()?;
        serde_json::to_vec(&(
            self.version,
            &self.key_id,
            self.issued_at,
            self.not_after,
            binding,
        ))
        .map_err(|_| DeliveryError)
    }
}

#[cfg(any(test, feature = "telegraph"))]
fn read_key(path: &Path) -> Result<Zeroizing<String>, DeliveryError> {
    if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(DeliveryError);
    }
    let file = File::open(path).map_err(|_| DeliveryError)?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(DeliveryError);
    }
    let mut encoded = Zeroizing::new(String::new());
    file.take(46)
        .read_to_string(&mut encoded)
        .map_err(|_| DeliveryError)?;
    if encoded.len() > 45 {
        return Err(DeliveryError);
    }
    Ok(encoded)
}

fn decode_key(encoded: &str) -> Result<Zeroizing<Vec<u8>>, DeliveryError> {
    if encoded.len() != 43 {
        return Err(DeliveryError);
    }
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(encoded).map_err(|_| DeliveryError)?);
    if bytes.len() != 32 || bytes.iter().all(|byte| *byte == 0) {
        return Err(DeliveryError);
    }
    Ok(bytes)
}

#[derive(Clone)]
pub struct SealingKey(<Suite as Kem>::PublicKey);

impl SealingKey {
    /// # Errors
    /// Returns an error for an invalid unpadded base64url X25519 public key.
    pub fn from_base64(encoded: &str) -> Result<Self, DeliveryError> {
        let bytes = decode_key(encoded)?;
        <Suite as Kem>::PublicKey::from_bytes(&bytes)
            .map(Self)
            .map_err(|_| DeliveryError)
    }

    #[must_use]
    pub fn to_base64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.to_bytes())
    }

    fn id(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.0.to_bytes()))
    }

    /// # Errors
    /// Rejects invalid bindings, elapsed lifetimes, oversized values and encryption failures.
    pub fn seal(&self, binding: &Binding<'_>, secret: &str) -> Result<Envelope, DeliveryError> {
        self.seal_at(binding, secret, Utc::now())
    }

    fn seal_at(
        &self,
        binding: &Binding<'_>,
        secret: &str,
        issued_at: DateTime<Utc>,
    ) -> Result<Envelope, DeliveryError> {
        self.seal_window(binding, secret, issued_at, false)
    }

    fn seal_window(
        &self,
        binding: &Binding<'_>,
        secret: &str,
        issued_at: DateTime<Utc>,
        retired: bool,
    ) -> Result<Envelope, DeliveryError> {
        let issued_at = issued_at.timestamp();
        let not_after = if retired {
            issued_at
        } else {
            (issued_at + DELIVERY_SECONDS).min(binding.expires_at.timestamp())
        };
        if secret.is_empty()
            || secret.len() > MAX_SECRET_BYTES
            || (!retired && not_after <= issued_at)
        {
            return Err(DeliveryError);
        }
        let mut envelope = Envelope {
            version: VERSION,
            key_id: self.id(),
            issued_at,
            not_after,
            enc: String::new(),
            ciphertext: String::new(),
        };
        let mut rng = StdRng::try_from_os_rng().map_err(|_| DeliveryError)?;
        let (enc, ciphertext) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Suite, _>(
            &OpModeS::Base,
            &self.0,
            INFO,
            secret.as_bytes(),
            &envelope.aad(binding)?,
            &mut rng,
        )
        .map_err(|_| DeliveryError)?;
        envelope.enc = URL_SAFE_NO_PAD.encode(enc.to_bytes());
        envelope.ciphertext = URL_SAFE_NO_PAD.encode(ciphertext);
        Ok(envelope)
    }
}

#[cfg(any(test, feature = "telegraph"))]
mod receiver;
#[cfg(any(test, feature = "telegraph"))]
pub use receiver::OpeningKey;

#[cfg(any(test, feature = "test-keys"))]
pub use receiver::{fixture_key, open_fixture};

#[cfg(test)]
mod tests;
