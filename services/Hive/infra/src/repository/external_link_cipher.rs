//! Application-layer AES-256-GCM encryption at rest for `external_links.provider_config`.
//!
//! Keys are loaded from `HIVE_EXTERNAL_LINK_KEY_FILE` (32 raw bytes or 64-char hex /
//! base64url). In hardened runtimes, missing keys or unencrypted legacy JSONB rows
//! fail closed; in non-hardened local/test runtimes without a configured key file,
//! a deterministic process-local development key keeps integration tests running
//! while still exercising the full AEAD seal/open path.

use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, UnboundKey, AES_256_GCM, NONCE_LEN};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rustycog::core::error::DomainError;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::sync::OnceLock;
use uuid::Uuid;
use zeroize::Zeroizing;

const SEALED_ENVELOPE_FIELD: &str = "__oodhive_sealed_v1";
const KEY_FILE_ENV: &str = "HIVE_EXTERNAL_LINK_KEY_FILE";
const DEV_FALLBACK_SEED: &[u8] = b"oodhive-dev-only-external-link-cipher-v1";

fn aad_bytes(organization_id: Uuid, link_id: Uuid, provider_id: Uuid) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(b"oodhive:external_link_config:v1:");
    out.extend_from_slice(organization_id.as_bytes());
    out.extend_from_slice(link_id.as_bytes());
    out.extend_from_slice(provider_id.as_bytes());
    out
}

fn decode_key_material(raw: &[u8]) -> Result<Zeroizing<[u8; 32]>, DomainError> {
    if raw.len() == 32 {
        let mut out = Zeroizing::new([0_u8; 32]);
        out.copy_from_slice(raw);
        return Ok(out);
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| DomainError::internal_error("invalid external link key encoding"))?
        .trim();
    if let Ok(decoded) = URL_SAFE_NO_PAD.decode(text) {
        if decoded.len() == 32 {
            let mut out = Zeroizing::new([0_u8; 32]);
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = Zeroizing::new([0_u8; 32]);
        let (pairs, _) = text.as_bytes().as_chunks::<2>();
        for (idx, chunk) in pairs.iter().enumerate() {
            let pair = std::str::from_utf8(chunk)
                .map_err(|_| DomainError::internal_error("invalid external link hex key"))?;
            out[idx] = u8::from_str_radix(pair, 16)
                .map_err(|_| DomainError::internal_error("invalid external link hex key"))?;
        }
        return Ok(out);
    }
    Err(DomainError::internal_error(
        "external link key file must contain 32 raw bytes, 64 hex chars, or 32-byte base64url",
    ))
}

fn load_key_for_env(
    key_file: Option<&str>,
    hardened: bool,
) -> Result<Zeroizing<[u8; 32]>, DomainError> {
    if let Some(path) = key_file.map(str::trim).filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path)
            .map_err(|_| DomainError::internal_error("failed to read external link key file"))?;
        return decode_key_material(&bytes);
    }
    if hardened {
        return Err(DomainError::internal_error(
            "HIVE_EXTERNAL_LINK_KEY_FILE is required in hardened runtime",
        ));
    }
    let digest = Sha256::digest(DEV_FALLBACK_SEED);
    let mut out = Zeroizing::new([0_u8; 32]);
    out.copy_from_slice(&digest);
    Ok(out)
}

fn process_key() -> Result<&'static Zeroizing<[u8; 32]>, DomainError> {
    static KEY: OnceLock<Result<Zeroizing<[u8; 32]>, String>> = OnceLock::new();
    let result = KEY.get_or_init(|| {
        let path = std::env::var(KEY_FILE_ENV).ok();
        let hardened = security_invariants::is_hardened_process_env();
        load_key_for_env(path.as_deref(), hardened).map_err(|e| e.to_string())
    });
    match result {
        Ok(key) => Ok(key),
        Err(msg) => Err(DomainError::internal_error(msg)),
    }
}

fn seal_with_key(
    key_bytes: &[u8; 32],
    organization_id: Uuid,
    link_id: Uuid,
    provider_id: Uuid,
    plaintext_json: &Value,
) -> Result<Value, DomainError> {
    let key = RandomizedNonceKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| DomainError::internal_error("external link cipher key init failed"))?;
    let mut buf =
        Zeroizing::new(serde_json::to_vec(plaintext_json).map_err(|_| {
            DomainError::internal_error("external link config serialization failed")
        })?);
    let aad = aad_bytes(organization_id, link_id, provider_id);
    let nonce = key
        .seal_in_place_append_tag(Aad::from(aad.as_slice()), &mut *buf)
        .map_err(|_| DomainError::internal_error("external link config encryption failed"))?;
    let mut payload = Vec::with_capacity(NONCE_LEN + buf.len());
    payload.extend_from_slice(nonce.as_ref());
    payload.extend_from_slice(&buf);
    Ok(json!({ SEALED_ENVELOPE_FIELD: URL_SAFE_NO_PAD.encode(payload) }))
}

fn open_with_key(
    key_bytes: &[u8; 32],
    organization_id: Uuid,
    link_id: Uuid,
    provider_id: Uuid,
    stored: Value,
    hardened: bool,
) -> Result<Value, DomainError> {
    let Some(encoded) = stored
        .as_object()
        .filter(|obj| obj.len() == 1)
        .and_then(|obj| obj.get(SEALED_ENVELOPE_FIELD))
        .and_then(Value::as_str)
    else {
        if hardened {
            return Err(DomainError::internal_error(
                "unencrypted external_links.provider_config row refused in hardened runtime",
            ));
        }
        return Ok(stored);
    };
    let raw = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| DomainError::internal_error("corrupt external link ciphertext"))?;
    if raw.len() <= NONCE_LEN {
        return Err(DomainError::internal_error(
            "truncated external link ciphertext",
        ));
    }
    let (nonce_bytes, ct) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce_bytes)
        .map_err(|_| DomainError::internal_error("invalid external link nonce"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| DomainError::internal_error("external link cipher key init failed"))?;
    let key = aws_lc_rs::aead::LessSafeKey::new(unbound);
    let mut buf = Zeroizing::new(ct.to_vec());
    let aad = aad_bytes(organization_id, link_id, provider_id);
    let plaintext = key
        .open_in_place(nonce, Aad::from(aad.as_slice()), &mut buf)
        .map_err(|_| DomainError::internal_error("external link config decryption failed"))?;
    serde_json::from_slice(plaintext)
        .map_err(|_| DomainError::internal_error("invalid decrypted external link config JSON"))
}

/// Seal `provider_config` into an authenticated AES-256-GCM JSONB envelope bound to
/// `(organization_id, link_id, provider_id)`.
///
/// # Errors
///
/// Returns [`DomainError`] if key loading or AEAD encryption fails.
pub fn seal_provider_config(
    organization_id: Uuid,
    link_id: Uuid,
    provider_id: Uuid,
    plaintext_json: &Value,
) -> Result<Value, DomainError> {
    let key = process_key()?;
    seal_with_key(key, organization_id, link_id, provider_id, plaintext_json)
}

/// Open a sealed `provider_config` JSONB envelope, verifying its tenant AAD binding.
///
/// # Errors
///
/// Returns [`DomainError`] if authentication fails or a plaintext row is encountered
/// in a hardened runtime.
pub fn open_provider_config(
    organization_id: Uuid,
    link_id: Uuid,
    provider_id: Uuid,
    stored: Value,
) -> Result<Value, DomainError> {
    let key = process_key()?;
    let hardened = security_invariants::is_hardened_process_env();
    open_with_key(key, organization_id, link_id, provider_id, stored, hardened)
}

#[cfg(test)]
mod tests {
    use super::{
        decode_key_material, load_key_for_env, open_with_key, seal_with_key, SEALED_ENVELOPE_FIELD,
    };
    use base64::Engine as _;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn seals_opens_and_rejects_cross_tenant_aad_or_hardened_plaintext() {
        let key = load_key_for_env(None, false).expect("dev fallback key");
        assert!(load_key_for_env(None, true).is_err());

        let org_a = Uuid::new_v4();
        let org_b = Uuid::new_v4();
        let link = Uuid::new_v4();
        let provider = Uuid::new_v4();
        let secret_val = format!("ghs_{}", Uuid::new_v4().simple());
        let plain = json!({ "org": "acme", "api_token": secret_val });

        let sealed = seal_with_key(&key, org_a, link, provider, &plain).expect("seal");
        assert!(sealed.get(SEALED_ENVELOPE_FIELD).is_some());
        assert!(!sealed.to_string().contains(&secret_val));

        let opened =
            open_with_key(&key, org_a, link, provider, sealed.clone(), true).expect("open");
        assert_eq!(opened, plain);

        // Cross-tenant AAD mismatch fails closed.
        assert!(open_with_key(&key, org_b, link, provider, sealed, true).is_err());
        // Legacy plaintext row refused in hardened runtime, permitted in dev.
        assert!(open_with_key(&key, org_a, link, provider, plain.clone(), true).is_err());
        assert_eq!(
            open_with_key(&key, org_a, link, provider, plain.clone(), false).unwrap(),
            plain
        );

        let hex_key = "ab".repeat(32);
        assert_eq!(decode_key_material(hex_key.as_bytes()).unwrap()[0], 0xab);
        assert!(decode_key_material(b"too-short").is_err());
        assert!(decode_key_material(&[0xff_u8; 40]).is_err());

        // Raw 32-byte key and base64url 32-byte key decoding.
        let raw_32 = [0x42_u8; 32];
        assert_eq!(*decode_key_material(&raw_32).unwrap(), raw_32);
        let b64_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw_32);
        assert_eq!(*decode_key_material(b64_key.as_bytes()).unwrap(), raw_32);

        // File-backed key loading and missing-file refusal.
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("ext.key");
        std::fs::write(&key_file, &hex_key).unwrap();
        let loaded = load_key_for_env(key_file.to_str(), true).unwrap();
        assert_eq!(loaded[0], 0xab);
        assert!(load_key_for_env(Some("/nonexistent/hive-ext.key"), true).is_err());

        // Corrupt / truncated ciphertext envelopes fail closed.
        let bad_b64 = json!({ SEALED_ENVELOPE_FIELD: "!!!not-base64!!!" });
        assert!(open_with_key(&key, org_a, link, provider, bad_b64, true).is_err());
        let short_ct = json!({
            SEALED_ENVELOPE_FIELD: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([1_u8; 8])
        });
        assert!(open_with_key(&key, org_a, link, provider, short_ct, true).is_err());

        // Process-level helpers follow process RUN_ENV fail-closed semantics:
        // when RUN_ENV is unset without HIVE_EXTERNAL_LINK_KEY_FILE they refuse,
        // and under RUN_ENV=test/development they round-trip cleanly.
        if security_invariants::is_hardened_process_env()
            && std::env::var(super::KEY_FILE_ENV).is_err()
        {
            assert!(super::seal_provider_config(org_a, link, provider, &plain).is_err());
        } else {
            let sealed_proc =
                super::seal_provider_config(org_a, link, provider, &plain).expect("process seal");
            assert_eq!(
                super::open_provider_config(org_a, link, provider, sealed_proc)
                    .expect("process open"),
                plain
            );
        }
    }
}
