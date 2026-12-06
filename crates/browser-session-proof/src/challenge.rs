//! Authenticated server challenges for established sessions, with no stored slots.
//!
//! Successful verification establishes only the challenge binding. Admission
//! still requires the browser's signature, live session state and atomic
//! replay consumption.

use crate::BrowserProofError;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac as _};
use rand::{rngs::OsRng, RngCore as _};
use sha2::{Digest, Sha256};

const PROFILE: &[u8] = b"oodhive established-browser-challenge v1";
const VERSION: u8 = 1;
const TIME_END: usize = 1 + size_of::<i64>();
const PAYLOAD_LEN: usize = TIME_END + 32;
const ENVELOPE_LEN: usize = PAYLOAD_LEN + 32;
const ENCODED_LEN: usize = (8 * ENVELOPE_LEN).div_ceil(6);
const LIFETIME: Duration = Duration::seconds(60);

/// Shared MAC key and generation for the workers serving established sessions.
pub struct ChallengeKey {
    secret: [u8; 32],
    generation: [u8; 16],
}

/// Trusted session and operation context, independent of browser claims.
pub struct SessionBinding<'a> {
    /// Digest of the opaque session reference.
    pub session_digest: &'a [u8; 32],
    /// Epoch committed with this session.
    pub auth_epoch: u64,
    /// Digest of the immutable public key.
    pub key_thumbprint: &'a [u8; 32],
    /// Server-selected operation name.
    pub operation: &'a str,
    /// Actual HTTP method.
    pub method: &'a str,
    /// Exact canonical HTTPS target.
    pub uri: &'a str,
}

/// Verified envelope metadata to use with a signed proof and the replay ledger.
pub struct VerifiedChallenge {
    /// Digest of the exact canonical envelope.
    pub nonce_digest: [u8; 32],
    /// Inclusive server issue time.
    pub issued_at: DateTime<Utc>,
    /// Exclusive deadline.
    pub expires_at: DateTime<Utc>,
}

impl ChallengeKey {
    /// Construct from trusted deployment configuration, never request inputs.
    #[must_use]
    pub const fn new(secret: [u8; 32], generation: [u8; 16]) -> Self {
        Self { secret, generation }
    }

    /// Issue a challenge without reserving any server-side slot.
    ///
    /// # Errors
    /// Returns a redacted error for invalid context or an unavailable random source.
    pub fn issue(
        &self,
        binding: &SessionBinding<'_>,
        now: DateTime<Utc>,
    ) -> Result<String, BrowserProofError> {
        let mut envelope = [0; ENVELOPE_LEN];
        envelope[0] = VERSION;
        envelope[1..TIME_END].copy_from_slice(&now.timestamp_millis().to_be_bytes());
        OsRng
            .try_fill_bytes(&mut envelope[TIME_END..PAYLOAD_LEN])
            .map_err(|_| BrowserProofError)?;
        let tag = self
            .mac(binding, &envelope[..PAYLOAD_LEN])?
            .finalize()
            .into_bytes();
        envelope[PAYLOAD_LEN..].copy_from_slice(&tag);
        Ok(URL_SAFE_NO_PAD.encode(envelope))
    }

    /// Validate the canonical envelope and its exact binding and lifetime.
    ///
    /// # Errors
    /// Returns a redacted error for malformed, expired or unbound challenges.
    pub fn verify(
        &self,
        binding: &SessionBinding<'_>,
        nonce: &str,
        now: DateTime<Utc>,
    ) -> Result<VerifiedChallenge, BrowserProofError> {
        if nonce.len() != ENCODED_LEN {
            return Err(BrowserProofError);
        }
        let decoded = URL_SAFE_NO_PAD
            .decode(nonce)
            .map_err(|_| BrowserProofError)?;
        let envelope: [u8; ENVELOPE_LEN] = decoded.try_into().map_err(|_| BrowserProofError)?;
        if envelope[0] != VERSION || URL_SAFE_NO_PAD.encode(envelope) != nonce {
            return Err(BrowserProofError);
        }
        let (payload, tag) = envelope.split_at(PAYLOAD_LEN);
        self.mac(binding, payload)?
            .verify_slice(tag)
            .map_err(|_| BrowserProofError)?;

        let issue_millis = i64::from_be_bytes(
            payload[1..TIME_END]
                .try_into()
                .map_err(|_| BrowserProofError)?,
        );
        let issued_at = DateTime::from_timestamp_millis(issue_millis).ok_or(BrowserProofError)?;
        let expires_at = issued_at
            .checked_add_signed(LIFETIME)
            .ok_or(BrowserProofError)?;
        if now < issued_at || now >= expires_at {
            return Err(BrowserProofError);
        }
        Ok(VerifiedChallenge {
            nonce_digest: Sha256::digest(nonce.as_bytes()).into(),
            issued_at,
            expires_at,
        })
    }

    fn mac(
        &self,
        binding: &SessionBinding<'_>,
        payload: &[u8],
    ) -> Result<Hmac<Sha256>, BrowserProofError> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.secret).map_err(|_| BrowserProofError)?;
        mac.update(PROFILE);
        mac.update(&self.generation);
        mac.update(payload);
        mac.update(binding.session_digest);
        mac.update(&binding.auth_epoch.to_be_bytes());
        mac.update(binding.key_thumbprint);
        for (value, limit) in [
            (binding.operation, 32),
            (binding.method, 16),
            (binding.uri, 2048),
        ] {
            if value.is_empty() || value.len() > limit {
                return Err(BrowserProofError);
            }
            let len = u16::try_from(value.len()).map_err(|_| BrowserProofError)?;
            mac.update(&len.to_be_bytes());
            mac.update(value.as_bytes());
        }
        Ok(mac)
    }
}
