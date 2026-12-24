//! Post-quantum dual-signature (`ML-DSA-87` + `SLH-DSA-SHAKE-256f`) verification
//! for Apparatus materialization envelopes (ADR 0511 / STORY-022.03).
//!
//! Opt-in via `APPARATUS_PQ_TRUST_BUNDLE_PATH`: when unset (local dev), envelope
//! admission retains zero-friction Cosign-only flow; when configured (production),
//! admission fails closed unless both independent FIPS 204 and FIPS 205 signatures
//! verify against operator-pinned keys over canonical JCS envelope bytes.

use crate::admit::AdmitError;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use transit_transport::signing_authority::{
    AttachedSignature, DualSigningAuthority, KeyLifecycle, PostQuantumVerifier, SignatureAlgorithm,
    TrustedSigningKey,
};

/// Operator-configured path to the JSON PQ trust bundle (fail-closed when set).
pub const PQ_TRUST_BUNDLE_PATH_ENV: &str = "APPARATUS_PQ_TRUST_BUNDLE_PATH";

/// Domain-separation context bound into every PQ envelope signature.
pub const PQ_ENVELOPE_PURPOSE: &str = "apparatus-envelope-v1";

const MAX_TRUST_BUNDLE_BYTES: usize = 256 * 1024;
const MAX_SIGNATURE_BYTES: usize = 64 * 1024;

/// Detached post-quantum signature carried inside an Apparatus envelope document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PqAttachedSignature {
    /// Operator-assigned signing key identifier.
    pub key_id: String,
    /// Algorithm token: `"ml-dsa-87"` or `"slh-dsa-cat5"`.
    pub algorithm: String,
    /// Standard base64-encoded raw FIPS 204 / FIPS 205 signature bytes.
    pub signature_base64: String,
}

/// Operator-owned PQ trust bundle loaded from local disk (never from untrusted envelopes).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PqTrustBundle {
    /// Expected trusted issuer authority identifier.
    pub issuer: String,
    /// Domain-separation purpose string (must equal [`PQ_ENVELOPE_PURPOSE`]).
    pub purpose: String,
    /// Pinned public keys with explicit lifecycle state.
    pub keys: Vec<PqTrustKeyEntry>,
}

/// One operator-pinned post-quantum public key entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PqTrustKeyEntry {
    /// Unique operator key identifier.
    pub key_id: String,
    /// Algorithm token: `"ml-dsa-87"` or `"slh-dsa-cat5"`.
    pub algorithm: String,
    /// Lifecycle state: `"active"`, `"previous_overlap"`, or `"retired"`.
    pub lifecycle: String,
    /// Standard base64-encoded raw verifying key bytes.
    pub public_key_base64: String,
}

#[derive(Serialize)]
struct CanonicalEnvelopeBinding<'a> {
    cri_image: &'a str,
    descriptor_digest: &'a str,
}

/// Canonical RFC 8785 JCS bytes signed by both independent PQ keys.
///
/// # Errors
/// Returns [`AdmitError`] if serialization fails.
pub fn canonical_envelope_binding_bytes(
    descriptor_digest: &str,
    cri_image: &str,
) -> Result<Vec<u8>, AdmitError> {
    serde_jcs::to_vec(&CanonicalEnvelopeBinding {
        cri_image,
        descriptor_digest,
    })
    .map_err(|_| AdmitError::new("failed to canonicalize PQ envelope binding"))
}

fn parse_algorithm(raw: &str) -> Result<SignatureAlgorithm, AdmitError> {
    match raw {
        "ml-dsa-87" => Ok(SignatureAlgorithm::MlDsa87),
        "slh-dsa-cat5" => Ok(SignatureAlgorithm::SlhDsaCat5),
        _ => Err(AdmitError::new("unsupported PQ signature algorithm")),
    }
}

fn parse_lifecycle(raw: &str) -> Result<KeyLifecycle, AdmitError> {
    match raw {
        "active" => Ok(KeyLifecycle::Active),
        "previous_overlap" => Ok(KeyLifecycle::PreviousOverlap),
        "retired" => Ok(KeyLifecycle::Retired),
        _ => Err(AdmitError::new("unsupported PQ key lifecycle")),
    }
}

fn load_authority(bundle_path: &Path) -> Result<(String, DualSigningAuthority), AdmitError> {
    let raw = fs::read(bundle_path).map_err(|_| AdmitError::new("PQ trust bundle unreadable"))?;
    if raw.is_empty() || raw.len() > MAX_TRUST_BUNDLE_BYTES {
        return Err(AdmitError::new("PQ trust bundle size invalid"));
    }
    let bundle: PqTrustBundle =
        serde_json::from_slice(&raw).map_err(|_| AdmitError::new("PQ trust bundle invalid"))?;
    if bundle.issuer.trim().is_empty() || bundle.purpose != PQ_ENVELOPE_PURPOSE {
        return Err(AdmitError::new(
            "PQ trust bundle issuer or purpose mismatch",
        ));
    }
    let mut keys = Vec::with_capacity(bundle.keys.len());
    for entry in bundle.keys {
        if entry.key_id.trim().is_empty() {
            return Err(AdmitError::new("PQ trust bundle key_id empty"));
        }
        let public_key = STANDARD
            .decode(&entry.public_key_base64)
            .map_err(|_| AdmitError::new("PQ trust bundle key base64 invalid"))?;
        keys.push(TrustedSigningKey {
            key_id: entry.key_id,
            issuer: bundle.issuer.clone(),
            algorithm: parse_algorithm(&entry.algorithm)?,
            allowed_purpose: bundle.purpose.clone(),
            lifecycle: parse_lifecycle(&entry.lifecycle)?,
            public_key,
        });
    }
    let authority = DualSigningAuthority::new(keys)
        .map_err(|_| AdmitError::new("PQ trust bundle authority rejected"))?;
    Ok((bundle.issuer, authority))
}

/// Verify both independent FIPS 204 (`ML-DSA-87`) and FIPS 205 (`SLH-DSA-SHAKE-256f`)
/// signatures against the operator-pinned trust bundle file.
///
/// # Errors
/// Fails closed if the bundle is invalid, any signature is missing/malformed, a key is
/// retired or untrusted, or cryptographic verification fails.
pub fn verify_envelope_pq_signatures(
    bundle_path: &Path,
    descriptor_digest: &str,
    cri_image: &str,
    signatures: &[PqAttachedSignature],
) -> Result<(), AdmitError> {
    if signatures.len() != 2 {
        return Err(AdmitError::new(
            "PQ dual-signature requires exactly two independent signatures",
        ));
    }
    let (issuer, authority) = load_authority(bundle_path)?;
    let canonical = canonical_envelope_binding_bytes(descriptor_digest, cri_image)?;
    let mut decoded = Vec::with_capacity(signatures.len());
    for sig in signatures {
        let algorithm = parse_algorithm(&sig.algorithm)?;
        let bytes = STANDARD
            .decode(&sig.signature_base64)
            .map_err(|_| AdmitError::new("PQ signature base64 invalid"))?;
        if bytes.is_empty() || bytes.len() > MAX_SIGNATURE_BYTES {
            return Err(AdmitError::new("PQ signature size invalid"));
        }
        decoded.push((sig.key_id.as_str(), algorithm, bytes));
    }
    let attached: Vec<AttachedSignature<'_>> = decoded
        .iter()
        .map(|(key_id, algorithm, bytes)| AttachedSignature {
            key_id,
            algorithm: *algorithm,
            signature: bytes.as_slice(),
        })
        .collect();
    authority
        .verify_dual(
            &PostQuantumVerifier,
            &issuer,
            PQ_ENVELOPE_PURPOSE,
            &canonical,
            &attached,
        )
        .map_err(|_| AdmitError::new("PQ dual-signature verification failed"))
}

/// Enforce PQ dual-signature verification whenever [`PQ_TRUST_BUNDLE_PATH_ENV`] is configured.
///
/// # Errors
/// Fails closed if the trust bundle is configured and signatures are absent or invalid.
pub fn verify_envelope_pq_if_configured(
    descriptor_digest: &str,
    cri_image: &str,
    signatures: Option<&[PqAttachedSignature]>,
) -> Result<(), AdmitError> {
    let Some(path) = std::env::var(PQ_TRUST_BUNDLE_PATH_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
    else {
        return Ok(());
    };
    let sigs = signatures.ok_or_else(|| {
        AdmitError::new("PQ trust bundle active but envelope lacks pq_signatures")
    })?;
    verify_envelope_pq_signatures(Path::new(path.trim()), descriptor_digest, cri_image, sigs)
}

#[cfg(test)]
mod tests {
    use super::{
        canonical_envelope_binding_bytes, verify_envelope_pq_signatures, PqAttachedSignature,
        PqTrustBundle, PqTrustKeyEntry, PQ_ENVELOPE_PURPOSE,
    };
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::io::Write as _;
    use transit_transport::signing_authority::{
        sign_mldsa87_deterministic, sign_slhdsa_cat5_deterministic,
    };

    const DESCRIPTOR: &str =
        "sha256:98ba747fc572de29d76dfd08f92537782bf0353b652adcace10200020ee560cf";
    const CRI_IMAGE: &str =
        "ghcr.io/djoe-denne/oodhive-plugin@sha256:07b9e8aa1f1ee8a78d50cc142798778a1ee47c2da95d5de94575bd4ed20c70ab";

    fn write_bundle(bundle: &PqTrustBundle) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().expect("temp trust bundle");
        let bytes = serde_json::to_vec(bundle).expect("serialize bundle");
        file.write_all(&bytes).expect("write bundle");
        file
    }

    #[test]
    fn verifies_real_fips204_and_fips205_dual_signed_envelope_and_fails_closed_on_tamper() {
        let canonical = canonical_envelope_binding_bytes(DESCRIPTOR, CRI_IMAGE).expect("jcs");
        let (ml_pk, ml_sig) =
            sign_mldsa87_deterministic(&[0x42; 32], PQ_ENVELOPE_PURPOSE, &canonical)
                .expect("ml-dsa-87 sign");
        let (slh_pk, slh_sig) = sign_slhdsa_cat5_deterministic(
            &[0x11; 32],
            &[0x22; 32],
            &[0x33; 32],
            PQ_ENVELOPE_PURPOSE,
            &canonical,
        )
        .expect("slh-dsa-cat5 sign");

        let bundle = PqTrustBundle {
            issuer: "oodhive-release-authority".to_owned(),
            purpose: PQ_ENVELOPE_PURPOSE.to_owned(),
            keys: vec![
                PqTrustKeyEntry {
                    key_id: "pq-mldsa87-2026".to_owned(),
                    algorithm: "ml-dsa-87".to_owned(),
                    lifecycle: "active".to_owned(),
                    public_key_base64: STANDARD.encode(&ml_pk),
                },
                PqTrustKeyEntry {
                    key_id: "pq-slhdsa-2026".to_owned(),
                    algorithm: "slh-dsa-cat5".to_owned(),
                    lifecycle: "active".to_owned(),
                    public_key_base64: STANDARD.encode(&slh_pk),
                },
            ],
        };
        let file = write_bundle(&bundle);
        let sigs = vec![
            PqAttachedSignature {
                key_id: "pq-mldsa87-2026".to_owned(),
                algorithm: "ml-dsa-87".to_owned(),
                signature_base64: STANDARD.encode(&ml_sig),
            },
            PqAttachedSignature {
                key_id: "pq-slhdsa-2026".to_owned(),
                algorithm: "slh-dsa-cat5".to_owned(),
                signature_base64: STANDARD.encode(&slh_sig),
            },
        ];

        assert!(verify_envelope_pq_signatures(file.path(), DESCRIPTOR, CRI_IMAGE, &sigs).is_ok());
        // Single signature fails closed.
        assert!(
            verify_envelope_pq_signatures(file.path(), DESCRIPTOR, CRI_IMAGE, &sigs[..1]).is_err()
        );
        // Tampered CRI image digest fails closed.
        let tampered_cri =
            "ghcr.io/djoe-denne/oodhive-plugin@sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert!(
            verify_envelope_pq_signatures(file.path(), DESCRIPTOR, tampered_cri, &sigs).is_err()
        );
        // Emergency-retired key fails closed.
        let mut retired = bundle;
        retired.keys[0].lifecycle = "retired".to_owned();
        let retired_file = write_bundle(&retired);
        assert!(
            verify_envelope_pq_signatures(retired_file.path(), DESCRIPTOR, CRI_IMAGE, &sigs)
                .is_err()
        );
    }
}
