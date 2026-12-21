use super::{
    decode_key, read_key, Binding, DeliveryError, Envelope, SealingKey, Suite, DELIVERY_SECONDS,
    INFO, MAX_SECRET_BYTES, VERSION,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use hpke::{aead::ChaCha20Poly1305, kdf::HkdfSha256, Deserializable, Kem, OpModeR};
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(any(test, feature = "test-keys"))]
use super::Purpose;
#[cfg(any(test, feature = "test-keys"))]
use rand::{rngs::StdRng, SeedableRng};

/// Kept only in Telegraph's composition root and its email adapter.
#[derive(Clone)]
pub struct OpeningKey(<Suite as Kem>::PrivateKey);

impl OpeningKey {
    /// # Errors
    /// Returns an error for an invalid unpadded base64url X25519 private key.
    pub fn from_base64(encoded: &str) -> Result<Self, DeliveryError> {
        let bytes = decode_key(encoded)?;
        <Suite as Kem>::PrivateKey::from_bytes(&bytes)
            .map(Self)
            .map_err(|_| DeliveryError)
    }

    /// # Errors
    /// Returns an error for an absent, oversized or malformed private key file.
    pub fn read(path: &Path) -> Result<Self, DeliveryError> {
        Self::from_base64(read_key(path)?.trim_end_matches(['\r', '\n']))
    }

    #[must_use]
    pub fn public_key(&self) -> SealingKey {
        SealingKey(Suite::sk_to_pk(&self.0))
    }

    /// # Errors
    /// Rejects mismatched context, unsupported versions, stale or invalid ciphertext.
    pub fn open(
        &self,
        binding: &Binding<'_>,
        envelope: &Envelope,
    ) -> Result<Zeroizing<String>, DeliveryError> {
        self.open_at(binding, envelope, Utc::now().timestamp())
    }

    pub(super) fn open_at(
        &self,
        binding: &Binding<'_>,
        envelope: &Envelope,
        now: i64,
    ) -> Result<Zeroizing<String>, DeliveryError> {
        if envelope.version != VERSION
            || envelope.issued_at > now
            || now >= envelope.not_after
            || envelope.not_after > envelope.issued_at.saturating_add(DELIVERY_SECONDS)
            || envelope.not_after > binding.expires_at.timestamp()
            || envelope.key_id != self.public_key().id()
            || envelope.enc.len() != 43
            || envelope.ciphertext.len() > 5500
        {
            return Err(DeliveryError);
        }
        let enc = URL_SAFE_NO_PAD
            .decode(&envelope.enc)
            .map_err(|_| DeliveryError)?;
        let enc = <Suite as Kem>::EncappedKey::from_bytes(&enc).map_err(|_| DeliveryError)?;
        let ciphertext = URL_SAFE_NO_PAD
            .decode(&envelope.ciphertext)
            .map_err(|_| DeliveryError)?;
        if !(17..=MAX_SECRET_BYTES + 16).contains(&ciphertext.len()) {
            return Err(DeliveryError);
        }
        let plaintext = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, Suite>(
            &OpModeR::Base,
            &self.0,
            &enc,
            INFO,
            &ciphertext,
            &envelope.aad(binding)?,
        )
        .map_err(|_| DeliveryError)?;
        String::from_utf8(plaintext)
            .map(Zeroizing::new)
            .map_err(|_| DeliveryError)
    }
}

/// One synthetic receiver per test process. Production never falls back to this key.
#[cfg(any(test, feature = "test-keys"))]
#[must_use]
pub fn fixture_key() -> &'static OpeningKey {
    static FIXTURE: std::sync::OnceLock<OpeningKey> = std::sync::OnceLock::new();
    FIXTURE.get_or_init(|| OpeningKey(Suite::gen_keypair(&mut StdRng::from_os_rng()).0))
}

/// Open a synthetic outbox payload in tests without giving a producer a production key.
///
/// # Errors
/// Rejects a missing binding, invalid envelope or stale proof.
#[cfg(any(test, feature = "test-keys"))]
pub fn open_fixture(
    payload: &serde_json::Value,
    purpose: Purpose,
) -> Result<Zeroizing<String>, DeliveryError> {
    let data = payload.get("data").unwrap_or(payload);
    let binding = Binding {
        purpose,
        event_id: serde_json::from_value(data["event_id"].clone()).map_err(|_| DeliveryError)?,
        aggregate_id: serde_json::from_value(data["aggregate_id"].clone())
            .map_err(|_| DeliveryError)?,
        invitation_id: serde_json::from_value(data["invitation_id"].clone())
            .map_err(|_| DeliveryError)?,
        recipient: data["email"].as_str().ok_or(DeliveryError)?,
        expires_at: serde_json::from_value(data["expires_at"].clone())
            .map_err(|_| DeliveryError)?,
    };
    let envelope = serde_json::from_value(data["delivery"].clone()).map_err(|_| DeliveryError)?;
    fixture_key().open(&binding, &envelope)
}
