//! Provisioned local `PEM` `SigningProvider` for explicitly allowed dev/test only.

use async_trait::async_trait;
use iam_domain::error::DomainError;
use iam_domain::port::{SigningCapabilities, SigningProvider};
use rsa::{
    pkcs1::{RsaPrivateKeyRef, Version, ALGORITHM_ID},
    pkcs8::{PrivateKeyInfoRef, SecretDocument},
    sha2::Sha256,
    traits::PublicKeyParts,
    BoxedUint, PrivateKey,
};

/// Signs digests with an in-memory RSA private key (PKCS#8 PEM).
#[derive(Clone)]
pub struct PemSigningProvider {
    private_key: PrivateKey,
    public_key_pem: String,
}

impl PemSigningProvider {
    /// Build from PKCS#8 private PEM and SPKI public PEM.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if either PEM is invalid or their normalized n/e
    /// do not match. The composition root must first allow `LocalInsecure` or
    /// `IsolatedTest`; this provider has `Sign`/`GetPublicKey`, no Create/Rotate ability.
    pub fn new(
        private_key_pem: &str,
        public_key_pem: impl Into<String>,
    ) -> Result<Self, DomainError> {
        let error = || DomainError::AuthorizationError("invalid or mismatched RSA key pair".into());
        let private_key = decode_pem_signing_key(private_key_pem).ok_or_else(error)?;
        let public_key_pem = public_key_pem.into();
        let public = iam_domain::entity::signing_key::parse_signing_public_key(&public_key_pem)
            .map_err(|_| error())?;
        let derived = private_key.to_public_key();
        if derived.n_bytes() != public.n_bytes() || derived.e_bytes() != public.e_bytes() {
            return Err(error());
        }
        Ok(Self {
            private_key,
            public_key_pem,
        })
    }
}

fn decode_pem_signing_key(pem: &str) -> Option<PrivateKey> {
    let (label, document) = SecretDocument::from_pem(pem).ok()?;
    if label != "PRIVATE KEY" {
        return None;
    }
    let info = PrivateKeyInfoRef::try_from(document.as_bytes()).ok()?;
    if info.algorithm != ALGORITHM_ID {
        return None;
    }
    let key = RsaPrivateKeyRef::try_from(info.private_key).ok()?;
    let modulus = key.modulus.as_bytes();
    let exponent = key.public_exponent.as_bytes();
    if key.version() != Version::TwoPrime || modulus.len() > 1024 || exponent.len() > 8 {
        return None;
    }
    // This local-only PEM provider has always accepted unbalanced two-prime
    // keys. Always use the public modulus width, regardless of secret sizes.
    let bits = u32::try_from(modulus.len()).ok()? * 8;
    let modulus_width = |bytes| BoxedUint::from_be_slice(bytes, bits).ok();
    PrivateKey::from_components_with_wide_primes(
        modulus_width(modulus)?,
        BoxedUint::from_be_slice_vartime(exponent),
        modulus_width(key.private_exponent.as_bytes())?,
        vec![
            modulus_width(key.prime1.as_bytes())?,
            modulus_width(key.prime2.as_bytes())?,
        ],
    )
    .ok()
}

#[async_trait]
impl SigningProvider for PemSigningProvider {
    async fn sign_digest(&self, digest: &[u8]) -> Result<Vec<u8>, DomainError> {
        self.private_key
            .pkcs1v15_sign_prehash::<Sha256>(digest)
            .map_err(|e| DomainError::AuthorizationError(format!("RSA PKCS1v15 sign failed: {e}")))
    }

    async fn public_key(&self) -> Result<String, DomainError> {
        Ok(self.public_key_pem.clone())
    }

    fn capabilities(&self) -> SigningCapabilities {
        SigningCapabilities {
            sign_digest: true,
            public_key_available: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto_bigint::{ConcatenatingMul, NonZero, Resize};
    use rand_10::{rngs::StdRng, SeedableRng};
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
    use rsa::traits::PrivateKeyParts;
    use sha2::{Digest, Sha256};

    // Minimal self-check that PEM provider signs a digest (key from rustycog test fixtures).
    #[tokio::test]
    async fn pem_signs_sha256_digest() {
        let private = include_str!("../../../config/keys/test-platform.pem");
        let public = include_str!("../../../config/keys/test-platform.pub");
        let provider = PemSigningProvider::new(private, public).expect("pem");
        let digest = Sha256::digest(b"signing-input");
        let sig = provider.sign_digest(&digest).await.expect("sign");
        let has_signature = !sig.is_empty();
        assert!(has_signature, "signature is present");
        assert!(provider.capabilities().sign_digest);
    }

    #[tokio::test]
    async fn pem_signs_with_legacy_unbalanced_rsa_factors() {
        let mut rng = StdRng::seed_from_u64(1305);
        let large_pair = PrivateKey::new(&mut rng, 3072).unwrap();
        let small_pair = PrivateKey::new(&mut rng, 2048).unwrap();
        let p = large_pair.primes()[0].as_ref();
        let q = small_pair.primes()[0].as_ref();
        let modulus = p.concatenating_mul(q);
        assert!(p.bit_width_vartime() > modulus.bit_width_vartime().div_ceil(2));
        let phi = (p - &BoxedUint::one()).concatenating_mul(&(q - &BoxedUint::one()));
        let exponent = large_pair.e().clone();
        let private_exponent = (&exponent)
            .resize_unchecked(phi.bits_precision())
            .invert_mod(&NonZero::new(phi).unwrap())
            .unwrap();
        let key = PrivateKey::from_components_with_wide_primes(
            modulus,
            exponent,
            private_exponent,
            vec![p.clone(), q.clone()],
        )
        .unwrap();
        let private = key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let public = key.to_public_key();
        let public_pem = public.to_public_key_pem(LineEnding::LF).unwrap();
        let provider = PemSigningProvider::new(&private, public_pem).unwrap();
        let digest = Sha256::digest(b"legacy-signing-input");
        let signature = provider.sign_digest(&digest).await.unwrap();
        public
            .pkcs1v15_verify_prehash::<rsa::sha2::Sha256>(&digest, &signature)
            .unwrap();
    }

    #[test]
    fn pem_constructor_rejects_two_valid_but_mismatched_pairs_before_any_bootstrap() {
        // Deliberately non-secret deterministic test pair B, distinct from fixture A.
        let other = PrivateKey::new(&mut StdRng::seed_from_u64(1304), 2048).unwrap();
        let private_b = other.to_pkcs8_pem(LineEnding::LF).unwrap();
        let public_b = other
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let private_a = include_str!("../../../config/keys/test-platform.pem");
        let public_a = include_str!("../../../config/keys/test-platform.pub");
        assert!(PemSigningProvider::new(private_b.as_str(), public_b.clone()).is_ok());
        assert!(PemSigningProvider::new(private_a, public_a).is_ok());
        let public_a_lf = public_a.replace("\r\n", "\n");
        assert!(PemSigningProvider::new(private_a, &public_a_lf).is_ok());
        assert!(PemSigningProvider::new(private_a, public_a_lf.replace('\n', "\r\n")).is_ok());
        for (private, public) in [
            (private_b.as_str(), public_a),
            (private_a, public_b.as_str()),
        ] {
            let error = PemSigningProvider::new(private, public)
                .err()
                .expect("pair mismatch");
            assert!(!format!("{error:?} {error}").contains("BEGIN"));
        }
        for (private, public) in [
            ("invalid-private-payload", public_a),
            (private_a, "invalid-public-payload"),
        ] {
            let error = PemSigningProvider::new(private, public)
                .err()
                .expect("invalid PEM");
            assert!(!format!("{error:?} {error}").contains("payload"));
        }
    }
}
