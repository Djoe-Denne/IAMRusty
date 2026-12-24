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
    /// Operator-assigned identifier for the signing key.
    pub key_id: String,
    /// Trusted issuer authority that owns the signing key.
    pub issuer: String,
    /// Approved post-quantum signature algorithm bound to this key.
    pub algorithm: SignatureAlgorithm,
    /// Domain-separation purpose string permitted for this key.
    pub allowed_purpose: String,
    /// Current rotation/revocation lifecycle state of the key.
    pub lifecycle: KeyLifecycle,
    /// Raw public-key material encoded per the bound algorithm's FIPS specification.
    pub public_key: Vec<u8>,
}

/// One detached signature attached to a protected object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedSignature<'a> {
    /// Identifier of the signing key claimed by the attached signature.
    pub key_id: &'a str,
    /// Algorithm claimed for the detached signature.
    pub algorithm: SignatureAlgorithm,
    /// Raw detached signature bytes.
    pub signature: &'a [u8],
}

/// Closed verification and containment failure categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigningAuthorityError {
    /// One or both required independent algorithms were omitted.
    MissingRequiredAlgorithm,
    /// The same algorithm or key identifier appeared more than once.
    DuplicateAlgorithmOrKey,
    /// The referenced key is not registered in the operator-pinned trust store.
    UnknownOrUntrustedKey,
    /// The referenced key has been retired or emergency-revoked.
    KeyRetired,
    /// The key is not authorized for the requested verification purpose.
    PurposeMismatch,
    /// The attached signature algorithm does not match the pinned key's algorithm.
    AlgorithmMismatch,
    /// Cryptographic verification of the signature bytes failed.
    InvalidSignature,
    /// The cryptographic provider or verification backend is unavailable.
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

/// Real NIST FIPS 204 (`ML-DSA-87`) + FIPS 205 (`SLH-DSA-SHAKE-256f`) verifier.
///
/// Uses domain-separated context verification (`ctx = purpose.as_bytes()`) so a signature
/// minted for one purpose can never validate under a different purpose.
#[derive(Clone, Copy, Debug, Default)]
pub struct PostQuantumVerifier;

impl SignatureVerifier for PostQuantumVerifier {
    fn verify(
        &self,
        algorithm: SignatureAlgorithm,
        public_key: &[u8],
        purpose: &str,
        content: &[u8],
        signature: &[u8],
    ) -> Result<(), SigningAuthorityError> {
        let ctx = purpose.as_bytes();
        if ctx.len() > 255 {
            return Err(SigningAuthorityError::PurposeMismatch);
        }
        match algorithm {
            SignatureAlgorithm::MlDsa87 => {
                let enc_vk = ml_dsa::EncodedVerifyingKey::<ml_dsa::MlDsa87>::try_from(public_key)
                    .map_err(|_| SigningAuthorityError::InvalidSignature)?;
                let vk = ml_dsa::VerifyingKey::<ml_dsa::MlDsa87>::decode(&enc_vk);
                let enc_sig = ml_dsa::EncodedSignature::<ml_dsa::MlDsa87>::try_from(signature)
                    .map_err(|_| SigningAuthorityError::InvalidSignature)?;
                let sig = ml_dsa::Signature::<ml_dsa::MlDsa87>::decode(&enc_sig)
                    .ok_or(SigningAuthorityError::InvalidSignature)?;
                if vk.verify_with_context(content, ctx, &sig) {
                    Ok(())
                } else {
                    Err(SigningAuthorityError::InvalidSignature)
                }
            }
            SignatureAlgorithm::SlhDsaCat5 => {
                let vk = slh_dsa::VerifyingKey::<slh_dsa::Shake256f>::try_from(public_key)
                    .map_err(|_| SigningAuthorityError::InvalidSignature)?;
                let sig = slh_dsa::Signature::<slh_dsa::Shake256f>::try_from(signature)
                    .map_err(|_| SigningAuthorityError::InvalidSignature)?;
                vk.try_verify_with_context(content, ctx, &sig)
                    .map_err(|_| SigningAuthorityError::InvalidSignature)
            }
        }
    }
}

/// Deterministic NIST FIPS 204 (`ML-DSA-87`) signer returning `(public_key, signature)`.
///
/// Uses `purpose.as_bytes()` as the domain-separation context to match [`PostQuantumVerifier`].
///
/// # Errors
/// Returns [`SigningAuthorityError::PurposeMismatch`] if `purpose` exceeds 255 bytes or
/// [`SigningAuthorityError::ProviderUnavailable`] if signing fails.
pub fn sign_mldsa87_deterministic(
    seed: &[u8; 32],
    purpose: &str,
    content: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), SigningAuthorityError> {
    use ml_dsa::{KeyExport as _, Keypair as _};
    let ctx = purpose.as_bytes();
    if ctx.len() > 255 {
        return Err(SigningAuthorityError::PurposeMismatch);
    }
    let ml_seed: ml_dsa::Seed = (*seed).into();
    let signer = ml_dsa::SigningKey::<ml_dsa::MlDsa87>::from_seed(&ml_seed);
    let public_key = signer.verifying_key().to_bytes().to_vec();
    let signature = signer
        .expanded_key()
        .sign_deterministic(content, ctx)
        .map_err(|_| SigningAuthorityError::ProviderUnavailable)?
        .encode()
        .to_vec();
    Ok((public_key, signature))
}

/// Deterministic NIST FIPS 205 (`SLH-DSA-SHAKE-256f`) signer returning `(public_key, signature)`.
///
/// Uses `purpose.as_bytes()` as the domain-separation context to match [`PostQuantumVerifier`].
///
/// # Errors
/// Returns [`SigningAuthorityError::PurposeMismatch`] if `purpose` exceeds 255 bytes or
/// [`SigningAuthorityError::ProviderUnavailable`] if signing fails.
pub fn sign_slhdsa_cat5_deterministic(
    sk_seed: &[u8; 32],
    sk_prf: &[u8; 32],
    pk_seed: &[u8; 32],
    purpose: &str,
    content: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), SigningAuthorityError> {
    use ml_dsa::Keypair as _;
    let ctx = purpose.as_bytes();
    if ctx.len() > 255 {
        return Err(SigningAuthorityError::PurposeMismatch);
    }
    let signer =
        slh_dsa::SigningKey::<slh_dsa::Shake256f>::slh_keygen_internal(sk_seed, sk_prf, pk_seed);
    let public_key = signer.verifying_key().to_bytes().to_vec();
    let signature = signer
        .try_sign_with_context(content, ctx, None)
        .map_err(|_| SigningAuthorityError::ProviderUnavailable)?
        .to_vec();
    Ok((public_key, signature))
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
    fn verifies_real_fips204_mldsa87_and_fips205_slhdsa_cat5_dual_signatures() {
        use super::{
            sign_mldsa87_deterministic, sign_slhdsa_cat5_deterministic, PostQuantumVerifier,
        };

        let purpose = "oodhive-web-manifest-v1";
        let content = b"sha256:8d969eef6ecad3c29a3a629280e686cf0c3f5d5a86aff3ca12020c923adc6c92";

        let (mldsa_verifying_bytes, mldsa_signature) =
            sign_mldsa87_deterministic(&[0x42_u8; 32], purpose, content)
                .expect("ml-dsa-87 deterministic sign");
        let (slhdsa_verifying_bytes, slhdsa_signature) = sign_slhdsa_cat5_deterministic(
            &[0x11_u8; 32],
            &[0x22_u8; 32],
            &[0x33_u8; 32],
            purpose,
            content,
        )
        .expect("slh-dsa-shake-256f sign");

        let authority = DualSigningAuthority::new(vec![
            TrustedSigningKey {
                key_id: "pq-mldsa87-2026".into(),
                issuer: "oodhive-release".into(),
                algorithm: SignatureAlgorithm::MlDsa87,
                allowed_purpose: purpose.into(),
                lifecycle: KeyLifecycle::Active,
                public_key: mldsa_verifying_bytes,
            },
            TrustedSigningKey {
                key_id: "pq-slhdsa256f-2026".into(),
                issuer: "oodhive-release".into(),
                algorithm: SignatureAlgorithm::SlhDsaCat5,
                allowed_purpose: purpose.into(),
                lifecycle: KeyLifecycle::Active,
                public_key: slhdsa_verifying_bytes,
            },
        ])
        .expect("pq authority");

        let valid = [
            AttachedSignature {
                key_id: "pq-mldsa87-2026",
                algorithm: SignatureAlgorithm::MlDsa87,
                signature: &mldsa_signature,
            },
            AttachedSignature {
                key_id: "pq-slhdsa256f-2026",
                algorithm: SignatureAlgorithm::SlhDsaCat5,
                signature: &slhdsa_signature,
            },
        ];
        assert!(authority
            .verify_dual(
                &PostQuantumVerifier,
                "oodhive-release",
                purpose,
                content,
                &valid
            )
            .is_ok());

        // 1-byte content tampering fails closed.
        assert_eq!(
            authority.verify_dual(
                &PostQuantumVerifier,
                "oodhive-release",
                purpose,
                b"tampered",
                &valid
            ),
            Err(SigningAuthorityError::InvalidSignature)
        );
    }

    #[test]
    fn rejects_malformed_pq_keys_signatures_and_oversized_purpose() {
        use super::{
            sign_mldsa87_deterministic, sign_slhdsa_cat5_deterministic, PostQuantumVerifier,
        };
        let long_purpose = "p".repeat(256);
        assert_eq!(
            sign_mldsa87_deterministic(&[0x01; 32], &long_purpose, b"body"),
            Err(SigningAuthorityError::PurposeMismatch)
        );
        assert_eq!(
            sign_slhdsa_cat5_deterministic(
                &[0x01; 32],
                &[0x02; 32],
                &[0x03; 32],
                &long_purpose,
                b"body"
            ),
            Err(SigningAuthorityError::PurposeMismatch)
        );
        assert_eq!(
            PostQuantumVerifier.verify(
                SignatureAlgorithm::MlDsa87,
                b"short-key",
                &long_purpose,
                b"body",
                b"short-sig"
            ),
            Err(SigningAuthorityError::PurposeMismatch)
        );
        assert_eq!(
            PostQuantumVerifier.verify(
                SignatureAlgorithm::MlDsa87,
                b"short-key",
                "web-manifest",
                b"body",
                b"short-sig"
            ),
            Err(SigningAuthorityError::InvalidSignature)
        );
        assert_eq!(
            PostQuantumVerifier.verify(
                SignatureAlgorithm::SlhDsaCat5,
                b"short-key",
                "web-manifest",
                b"body",
                b"short-sig"
            ),
            Err(SigningAuthorityError::InvalidSignature)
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
