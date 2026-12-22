//! Independent dual-signature verification (`ML-DSA-87` + Category-5 `SLH-DSA`) and
//! emergency key/profile retirement containment (STORY-022.03 & STORY-022.06).
//!
//! Protected objects requiring independent post-quantum signatures cannot select their
//! own trusted issuers, key roles, or fallback profiles: the verifier resolves both
//! independent key roles exclusively from operator-pinned trusted authority state.

use std::collections::{HashMap, HashSet};

/// Approved independent post-quantum signature algorithms for dual-signed objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureAlgorithm {
    /// FIPS 204 Module-Lattice-Based Digital Signature Algorithm (Level 5).
    MlDsa87,
    /// FIPS 205 Stateless Hash-Based Digital Signature Algorithm (Category 5, SHA-2 / SHAKE).
    SlhDsaCat5,
}

/// Lifecycle state of an operator-pinned signing key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyLifecycle {
    /// Active signing and verification key.
    Active,
    /// Bounded overlap window during scheduled rotation; verification allowed until expiry.
    PreviousOverlap,
    /// Immediately retired (scheduled expiry or emergency revocation); never accepted.
    Retired,
}

/// Operator-owned trusted key registration (never sourced from untrusted object headers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedSigningKey {
    pub key_id: String,
    pub issuer: String,
    pub algorithm: SignatureAlgorithm,
    pub allowed_purpose: String,
    pub lifecycle: KeyLifecycle,
    pub public_key: Vec<u8>,
}

/// One detached signature attached to a protected object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedSignature<'a> {
    pub key_id: &'a str,
    pub algorithm: SignatureAlgorithm,
    pub signature: &'a [u8],
}

/// Closed verification and containment failure categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigningAuthorityError {
    MissingRequiredAlgorithm,
    DuplicateAlgorithmOrKey,
    UnknownOrUntrustedKey,
    KeyRetired,
    PurposeMismatch,
    AlgorithmMismatch,
    InvalidSignature,
    ProviderUnavailable,
}

/// Pluggable cryptographic backend verifying a detached PQ signature over `(purpose || content)`.
pub trait SignatureVerifier: Send + Sync {
    /// Verify `signature` over `purpose` and exact `content` bytes using `public_key`.
    ///
    /// # Errors
    /// Returns [`SigningAuthorityError::InvalidSignature`] or [`SigningAuthorityError::ProviderUnavailable`].
    fn verify(
        &self,
        algorithm: SignatureAlgorithm,
        public_key: &[u8],
        purpose: &str,
        content: &[u8],
        signature: &[u8],
    ) -> Result<(), SigningAuthorityError>;
}

/// Operator-pinned trust store enforcing dual independent signatures and immediate retirement.
pub struct DualSigningAuthority {
    keys: HashMap<String, TrustedSigningKey>,
}

impl DualSigningAuthority {
    /// Build an authority exclusively from operator-trusted key registrations.
    /// Rejects duplicate `key_id` entries or ambiguous overlapping active keys per algorithm.
    ///
    /// # Errors
    /// Returns [`SigningAuthorityError::DuplicateAlgorithmOrKey`] if key IDs collide or
    /// more than two non-retired keys exist for the same `(issuer, purpose, algorithm)`.
    pub fn new(registrations: Vec<TrustedSigningKey>) -> Result<Self, SigningAuthorityError> {
        let mut keys = HashMap::with_capacity(registrations.len());
        let mut active_overlap_counts: HashMap<(&str, &str, SignatureAlgorithm), usize> =
            HashMap::new();
        for reg in &registrations {
            if reg.lifecycle != KeyLifecycle::Retired {
                let count = active_overlap_counts
                    .entry((&reg.issuer, &reg.allowed_purpose, reg.algorithm))
                    .or_insert(0);
                *count += 1;
                if *count > 2 {
                    return Err(SigningAuthorityError::DuplicateAlgorithmOrKey);
                }
            }
        }
        for reg in registrations {
            if keys.insert(reg.key_id.clone(), reg).is_some() {
                return Err(SigningAuthorityError::DuplicateAlgorithmOrKey);
            }
        }
        Ok(Self { keys })
    }

    /// Immediately retire `key_id` in response to emergency compromise or profile retirement.
    pub fn emergency_retire(&mut self, key_id: &str) -> bool {
        if let Some(key) = self.keys.get_mut(key_id) {
            key.lifecycle = KeyLifecycle::Retired;
            return true;
        }
        false
    }

    /// Verify that `signatures` contains exactly one valid `ML-DSA-87` signature and one valid
    /// `SLH-DSA` Category-5 signature from distinct trusted keys matching `expected_issuer`
    /// and `expected_purpose` over the exact `content` bytes.
    ///
    /// # Errors
    /// Fails closed on missing, duplicate, mismatched, retired, invalid, or unavailable checks.
    pub fn verify_dual(
        &self,
        verifier: &dyn SignatureVerifier,
        expected_issuer: &str,
        expected_purpose: &str,
        content: &[u8],
        signatures: &[AttachedSignature<'_>],
    ) -> Result<(), SigningAuthorityError> {
        if signatures.len() != 2 {
            return Err(SigningAuthorityError::MissingRequiredAlgorithm);
        }
        let mut seen_algorithms = HashSet::with_capacity(2);
        let mut seen_keys = HashSet::with_capacity(2);

        for sig in signatures {
            if !seen_algorithms.insert(sig.algorithm) || !seen_keys.insert(sig.key_id) {
                return Err(SigningAuthorityError::DuplicateAlgorithmOrKey);
            }
            let key = self
                .keys
                .get(sig.key_id)
                .ok_or(SigningAuthorityError::UnknownOrUntrustedKey)?;
            if key.issuer != expected_issuer {
                return Err(SigningAuthorityError::UnknownOrUntrustedKey);
            }
            if key.lifecycle == KeyLifecycle::Retired {
                return Err(SigningAuthorityError::KeyRetired);
            }
            if key.algorithm != sig.algorithm {
                return Err(SigningAuthorityError::AlgorithmMismatch);
            }
            if key.allowed_purpose != expected_purpose {
                return Err(SigningAuthorityError::PurposeMismatch);
            }
            verifier.verify(
                sig.algorithm,
                &key.public_key,
                expected_purpose,
                content,
                sig.signature,
            )?;
        }

        if !seen_algorithms.contains(&SignatureAlgorithm::MlDsa87)
            || !seen_algorithms.contains(&SignatureAlgorithm::SlhDsaCat5)
        {
            return Err(SigningAuthorityError::MissingRequiredAlgorithm);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AttachedSignature, DualSigningAuthority, KeyLifecycle, SignatureAlgorithm,
        SignatureVerifier, SigningAuthorityError, TrustedSigningKey,
    };

    struct ExactTagVerifier {
        available: bool,
    }

    impl SignatureVerifier for ExactTagVerifier {
        fn verify(
            &self,
            algorithm: SignatureAlgorithm,
            public_key: &[u8],
            purpose: &str,
            content: &[u8],
            signature: &[u8],
        ) -> Result<(), SigningAuthorityError> {
            if !self.available {
                return Err(SigningAuthorityError::ProviderUnavailable);
            }
            let expected = expected_tag(algorithm, public_key, purpose, content);
            if signature == expected.as_slice() {
                Ok(())
            } else {
                Err(SigningAuthorityError::InvalidSignature)
            }
        }
    }

    fn expected_tag(alg: SignatureAlgorithm, pk: &[u8], purpose: &str, content: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(match alg {
            SignatureAlgorithm::MlDsa87 => 1,
            SignatureAlgorithm::SlhDsaCat5 => 2,
        });
        out.extend_from_slice(pk);
        out.extend_from_slice(purpose.as_bytes());
        out.extend_from_slice(content);
        out
    }

    fn sample_authority() -> DualSigningAuthority {
        DualSigningAuthority::new(vec![
            TrustedSigningKey {
                key_id: "ml-1".into(),
                issuer: "oodhive-release".into(),
                algorithm: SignatureAlgorithm::MlDsa87,
                allowed_purpose: "web-manifest".into(),
                lifecycle: KeyLifecycle::Active,
                public_key: vec![0x11; 8],
            },
            TrustedSigningKey {
                key_id: "slh-1".into(),
                issuer: "oodhive-release".into(),
                algorithm: SignatureAlgorithm::SlhDsaCat5,
                allowed_purpose: "web-manifest".into(),
                lifecycle: KeyLifecycle::PreviousOverlap,
                public_key: vec![0x22; 8],
            },
        ])
        .expect("authority")
    }

    #[test]
    fn accepts_dual_independent_mldsa87_and_slhdsa_and_honors_emergency_retirement() {
        let mut auth = sample_authority();
        let verifier = ExactTagVerifier { available: true };
        let content = b"manifest-v1-sha256";
        let sig_ml = expected_tag(
            SignatureAlgorithm::MlDsa87,
            &[0x11; 8],
            "web-manifest",
            content,
        );
        let sig_slh = expected_tag(
            SignatureAlgorithm::SlhDsaCat5,
            &[0x22; 8],
            "web-manifest",
            content,
        );
        let valid = [
            AttachedSignature {
                key_id: "ml-1",
                algorithm: SignatureAlgorithm::MlDsa87,
                signature: &sig_ml,
            },
            AttachedSignature {
                key_id: "slh-1",
                algorithm: SignatureAlgorithm::SlhDsaCat5,
                signature: &sig_slh,
            },
        ];
        assert!(auth
            .verify_dual(
                &verifier,
                "oodhive-release",
                "web-manifest",
                content,
                &valid
            )
            .is_ok());
        assert!(auth.emergency_retire("slh-1"));
        assert!(!auth.emergency_retire("nonexistent"));
        assert_eq!(
            auth.verify_dual(
                &verifier,
                "oodhive-release",
                "web-manifest",
                content,
                &valid
            ),
            Err(SigningAuthorityError::KeyRetired)
        );
    }

    #[test]
    fn rejects_missing_duplicate_mismatched_tampered_and_unavailable_signatures() {
        let auth = sample_authority();
        let verifier = ExactTagVerifier { available: true };
        let content = b"manifest-v1-sha256";
        let sig_ml = expected_tag(
            SignatureAlgorithm::MlDsa87,
            &[0x11; 8],
            "web-manifest",
            content,
        );
        let sig_slh = expected_tag(
            SignatureAlgorithm::SlhDsaCat5,
            &[0x22; 8],
            "web-manifest",
            content,
        );
        let valid = [
            AttachedSignature {
                key_id: "ml-1",
                algorithm: SignatureAlgorithm::MlDsa87,
                signature: &sig_ml,
            },
            AttachedSignature {
                key_id: "slh-1",
                algorithm: SignatureAlgorithm::SlhDsaCat5,
                signature: &sig_slh,
            },
        ];
        assert_eq!(
            auth.verify_dual(
                &verifier,
                "oodhive-release",
                "web-manifest",
                content,
                &valid[..1]
            ),
            Err(SigningAuthorityError::MissingRequiredAlgorithm)
        );
        assert_eq!(
            auth.verify_dual(
                &verifier,
                "oodhive-release",
                "web-manifest",
                content,
                &[valid[0].clone(), valid[0].clone()]
            ),
            Err(SigningAuthorityError::DuplicateAlgorithmOrKey)
        );
        assert_eq!(
            auth.verify_dual(&verifier, "rogue-issuer", "web-manifest", content, &valid),
            Err(SigningAuthorityError::UnknownOrUntrustedKey)
        );
        assert_eq!(
            auth.verify_dual(
                &verifier,
                "oodhive-release",
                "other-purpose",
                content,
                &valid
            ),
            Err(SigningAuthorityError::PurposeMismatch)
        );
        assert_eq!(
            auth.verify_dual(
                &verifier,
                "oodhive-release",
                "web-manifest",
                b"tampered",
                &valid
            ),
            Err(SigningAuthorityError::InvalidSignature)
        );
        assert_eq!(
            auth.verify_dual(
                &ExactTagVerifier { available: false },
                "oodhive-release",
                "web-manifest",
                content,
                &valid
            ),
            Err(SigningAuthorityError::ProviderUnavailable)
        );
    }

    #[test]
    fn limits_overlap_window_to_at_most_active_plus_previous() {
        let keys = (0..3)
            .map(|idx| TrustedSigningKey {
                key_id: format!("ml-{idx}"),
                issuer: "oodhive-release".into(),
                algorithm: SignatureAlgorithm::MlDsa87,
                allowed_purpose: "web-manifest".into(),
                lifecycle: KeyLifecycle::Active,
                public_key: vec![idx; 8],
            })
            .collect();
        assert!(matches!(
            DualSigningAuthority::new(keys),
            Err(SigningAuthorityError::DuplicateAlgorithmOrKey)
        ));
    }
}
