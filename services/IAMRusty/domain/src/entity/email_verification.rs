use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

/// Represents an email verification token
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmailVerification {
    /// Unique identifier for the verification record
    pub id: Uuid,

    /// Email address to verify
    pub email: String,

    /// Hex-encoded SHA-256 verifier, never the email capability.
    pub token_digest: String,

    /// When the token expires
    pub expires_at: DateTime<Utc>,

    /// When the verification was created
    pub created_at: DateTime<Utc>,
}

impl EmailVerification {
    /// Creates a new email verification with a token that expires in the specified duration
    #[must_use]
    pub fn new(email: String, verification_token: String, expires_in_hours: i64) -> Self {
        let proof = Zeroizing::new(verification_token);
        Self::from_proof(email, &proof, expires_in_hours)
    }

    #[must_use]
    pub fn from_proof(email: String, proof: &str, expires_in_hours: i64) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email,
            token_digest: Self::digest(proof),
            expires_at: now + chrono::Duration::hours(expires_in_hours),
            created_at: now,
        }
    }

    /// # Errors
    /// Returns an error if the OS random source is unavailable.
    pub fn issue(email: String) -> Result<(Self, Zeroizing<String>), crate::error::DomainError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        rand::rngs::OsRng.try_fill_bytes(&mut *bytes).map_err(|_| {
            crate::error::DomainError::RepositoryError("Verification unavailable".into())
        })?;
        let proof = Zeroizing::new(hex::encode(*bytes));
        Ok((Self::from_proof(email, &proof, 24), proof))
    }

    #[must_use]
    pub fn digest(proof: &str) -> String {
        hex::encode(Sha256::digest(proof.as_bytes()))
    }

    /// Checks if the verification token has expired
    #[must_use]
    pub fn is_expired(&self) -> bool {
        Utc::now() >= self.expires_at
    }

    /// Checks if this verification token matches the provided token in constant time.
    #[must_use]
    pub fn matches_token(&self, token: &str) -> bool {
        let candidate = Self::digest(token);
        bool::from(self.token_digest.as_bytes().ct_eq(candidate.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_state_retains_a_digest_and_requires_the_original_proof() {
        let proof = "synthetic-legacy-verification-proof";
        let row = EmailVerification::new("invitee@example.test".into(), proof.into(), 24);
        assert!(row.matches_token(proof));
        assert!(!row.matches_token("different-proof"));
        assert!(!format!("{row:?}").contains(proof));
        assert!(!row.matches_token(&row.token_digest));
        assert_eq!(row.token_digest.len(), 64);
    }
}
