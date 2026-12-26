//! Authenticated AES-256-GCM encryption at rest for third-party OAuth `provider_tokens`.

use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::Utc;
use iam_domain::entity::provider::{Provider, ProviderTokens};
use sea_orm::{ActiveValue, DbErr, Set};
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::entity::provider_tokens;

const PREFIX: &str = "enc:v1:";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

fn load_key_bytes() -> Result<Zeroizing<[u8; KEY_LEN]>, DbErr> {
    let key_file = std::env::var("IAM_PROVIDER_TOKEN_KEY_FILE").ok();
    let key_raw = std::env::var("IAM_PROVIDER_TOKEN_KEY").ok();
    resolve_key_from(
        key_file.as_deref(),
        key_raw.as_deref(),
        security_invariants::is_hardened_process_env(),
    )
}

fn resolve_key_from(
    key_file: Option<&str>,
    key_raw: Option<&str>,
    hardened: bool,
) -> Result<Zeroizing<[u8; KEY_LEN]>, DbErr> {
    if let Some(trimmed) = key_file.map(str::trim).filter(|s| !s.is_empty()) {
        return read_key_file(Path::new(trimmed));
    }
    if let Some(trimmed) = key_raw.map(str::trim).filter(|s| !s.is_empty()) {
        return decode_key_material(trimmed.as_bytes());
    }
    if hardened {
        return Err(DbErr::Custom(
            "IAM_PROVIDER_TOKEN_KEY_FILE or IAM_PROVIDER_TOKEN_KEY is required in hardened runtimes"
                .into(),
        ));
    }
    // Deterministic local dev/test sealing key (never used in hardened runtimes).
    Ok(Zeroizing::new(*b"oodhive-local-dev-oauth-tok-key!"))
}

fn read_key_file(path: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, DbErr> {
    let mut raw = Zeroizing::new(Vec::with_capacity(KEY_LEN * 2 + 2));
    File::open(path)
        .and_then(|file| file.take((KEY_LEN * 2 + 2) as u64).read_to_end(&mut raw))
        .map_err(|_| DbErr::Custom("failed to read provider token sealing key".into()))?;
    decode_key_material(&raw)
}

fn decode_key_material(raw: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>, DbErr> {
    if raw.len() == KEY_LEN {
        let mut out = Zeroizing::new([0_u8; KEY_LEN]);
        out.copy_from_slice(raw);
        return Ok(out);
    }
    let trimmed = std::str::from_utf8(raw)
        .map_err(|_| DbErr::Custom("invalid provider token key encoding".into()))?
        .trim();
    if trimmed.len() == KEY_LEN * 2 {
        let decoded = Zeroizing::new(
            data_encoding::HEXLOWER_PERMISSIVE
                .decode(trimmed.as_bytes())
                .map_err(|_| DbErr::Custom("invalid hex provider token key".into()))?,
        );
        if decoded.len() == KEY_LEN {
            let mut out = Zeroizing::new([0_u8; KEY_LEN]);
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    Err(DbErr::Custom(
        "provider token key must be 32 raw bytes or 64 hex chars".into(),
    ))
}

fn aad_bytes(user_id: Uuid, provider: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(32 + provider.len());
    aad.extend_from_slice(b"IAM-OAUTH-TOKEN:");
    aad.extend_from_slice(user_id.as_bytes());
    aad.push(b':');
    aad.extend_from_slice(provider.as_bytes());
    aad
}

/// Seal a third-party OAuth token using AES-256-GCM bound to `(user_id, provider)`.
///
/// # Errors
/// Returns [`DbErr`] if no key is available in hardened mode or encryption fails.
pub fn seal_token(user_id: Uuid, provider: &str, plaintext: &str) -> Result<String, DbErr> {
    let key_bytes = load_key_bytes()?;
    seal_token_with_key(&key_bytes, user_id, provider, plaintext)
}

/// Seal an access token and optional refresh token pair bound to `(user_id, provider)`.
///
/// # Errors
/// Returns [`DbErr`] if no key is available in hardened mode or encryption fails.
pub fn seal_token_pair(
    user_id: Uuid,
    provider: &str,
    access_token: &str,
    refresh_token: Option<&str>,
) -> Result<(String, Option<String>), DbErr> {
    let sealed_access = seal_token(user_id, provider, access_token)?;
    let sealed_refresh = refresh_token
        .map(|tok| seal_token(user_id, provider, tok))
        .transpose()?;
    Ok((sealed_access, sealed_refresh))
}

/// Unseal a stored third-party OAuth token bound to `(user_id, provider)`.
///
/// Rejects unencrypted legacy plaintext rows in hardened runtimes.
///
/// # Errors
/// Returns [`DbErr`] if authentication fails or plaintext is found in hardened mode.
pub fn open_token(user_id: Uuid, provider: &str, stored: &str) -> Result<String, DbErr> {
    open_token_with_policy(
        user_id,
        provider,
        stored,
        security_invariants::is_hardened_process_env(),
    )
}

/// Unseal an optional access/refresh token pair bound to `(user_id, provider)`.
///
/// # Errors
/// Returns [`DbErr`] if decryption fails or legacy plaintext is rejected.
pub fn open_token_pair(
    user_id: Uuid,
    provider: &str,
    stored_access: Option<&str>,
    stored_refresh: Option<&str>,
) -> Result<Option<(String, Option<String>)>, DbErr> {
    let Some(access_raw) = stored_access else {
        return Ok(None);
    };
    let access = open_token(user_id, provider, access_raw)?;
    let refresh = stored_refresh
        .map(|tok| open_token(user_id, provider, tok))
        .transpose()?;
    Ok(Some((access, refresh)))
}

fn open_token_with_policy(
    user_id: Uuid,
    provider: &str,
    stored: &str,
    hardened: bool,
) -> Result<String, DbErr> {
    let Some(encoded) = stored.strip_prefix(PREFIX) else {
        if hardened {
            return Err(DbErr::Custom(
                "unencrypted provider token rejected in hardened runtime".into(),
            ));
        }
        return Ok(stored.to_owned());
    };
    let key_bytes = load_key_bytes()?;
    open_token_with_key(&key_bytes, user_id, provider, encoded)
}

fn seal_token_with_key(
    key_bytes: &[u8; KEY_LEN],
    user_id: Uuid,
    provider: &str,
    plaintext: &str,
) -> Result<String, DbErr> {
    let key = RandomizedNonceKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| DbErr::Custom("provider token cipher init failed".into()))?;
    let mut buf = Zeroizing::new(Vec::with_capacity(plaintext.len() + TAG_LEN));
    buf.extend_from_slice(plaintext.as_bytes());
    let nonce = key
        .seal_in_place_append_tag(Aad::from(aad_bytes(user_id, provider)), &mut *buf)
        .map_err(|_| DbErr::Custom("provider token encryption failed".into()))?;
    let mut combined = Vec::with_capacity(NONCE_LEN + buf.len());
    combined.extend_from_slice(nonce.as_ref());
    combined.extend_from_slice(&buf);
    Ok(format!("{PREFIX}{}", STANDARD.encode(combined)))
}

fn open_token_with_key(
    key_bytes: &[u8; KEY_LEN],
    user_id: Uuid,
    provider: &str,
    encoded: &str,
) -> Result<String, DbErr> {
    let key = RandomizedNonceKey::new(&AES_256_GCM, key_bytes)
        .map_err(|_| DbErr::Custom("provider token cipher init failed".into()))?;
    let raw = STANDARD
        .decode(encoded)
        .map_err(|_| DbErr::Custom("invalid sealed provider token base64".into()))?;
    if raw.len() < NONCE_LEN + TAG_LEN {
        return Err(DbErr::Custom("truncated sealed provider token".into()));
    }
    let (nonce_bytes, encrypted) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce_bytes)
        .map_err(|_| DbErr::Custom("invalid sealed provider token nonce".into()))?;
    let mut buf = Zeroizing::new(encrypted.to_vec());
    let plain = key
        .open_in_place(nonce, Aad::from(aad_bytes(user_id, provider)), &mut buf)
        .map_err(|_| DbErr::Custom("provider token decryption failed".into()))?;
    String::from_utf8(plain.to_vec())
        .map_err(|_| DbErr::Custom("decrypted provider token is not UTF-8".into()))
}

/// Build a new encrypted `provider_tokens::ActiveModel` ready for insert.
pub(super) fn build_active_model(
    user_id: Uuid,
    provider: &Provider,
    provider_user_id: String,
    tokens: &ProviderTokens,
    expires_in: Option<i32>,
) -> Result<provider_tokens::ActiveModel, DbErr> {
    let (sealed_access, sealed_refresh) = seal_token_pair(
        user_id,
        provider.as_str(),
        &tokens.access_token,
        tokens.refresh_token.as_deref(),
    )?;
    let now = Utc::now().naive_utc();
    Ok(provider_tokens::ActiveModel {
        id: ActiveValue::default(),
        user_id: Set(user_id),
        provider: Set(provider.as_str().to_string()),
        provider_user_id: Set(provider_user_id),
        access_token: Set(Some(sealed_access)),
        work_connection_id: Set(None),
        refresh_token: Set(sealed_refresh),
        expires_in: Set(expires_in),
        created_at: Set(now),
        updated_at: Set(now),
    })
}

/// Update an existing `provider_tokens::Model` with newly sealed tokens.
pub(super) fn apply_sealed_tokens(
    existing: provider_tokens::Model,
    provider_user_id: String,
    tokens: &ProviderTokens,
    expires_in: Option<i32>,
) -> Result<provider_tokens::ActiveModel, DbErr> {
    let (sealed_access, sealed_refresh) = seal_token_pair(
        existing.user_id,
        &existing.provider,
        &tokens.access_token,
        tokens.refresh_token.as_deref(),
    )?;
    let mut model = provider_tokens::ActiveModel::from(existing);
    model.provider_user_id = Set(provider_user_id);
    model.access_token = Set(Some(sealed_access));
    model.refresh_token = Set(sealed_refresh);
    model.expires_in = Set(expires_in);
    model.updated_at = Set(Utc::now().naive_utc());
    Ok(model)
}

/// Convert a persisted `provider_tokens::Model` into decrypted domain `ProviderTokens`.
pub(super) fn model_to_domain(
    model: &provider_tokens::Model,
) -> Result<Option<ProviderTokens>, DbErr> {
    let Some((access_token, refresh_token)) = open_token_pair(
        model.user_id,
        &model.provider,
        model.access_token.as_deref(),
        model.refresh_token.as_deref(),
    )?
    else {
        return Ok(None);
    };
    Ok(Some(ProviderTokens {
        access_token,
        refresh_token,
        expires_in: model.expires_in.and_then(|e| u64::try_from(e).ok()),
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        apply_sealed_tokens, build_active_model, decode_key_material, model_to_domain, open_token,
        open_token_pair, open_token_with_key, open_token_with_policy, read_key_file,
        resolve_key_from, seal_token, seal_token_pair, seal_token_with_key, PREFIX,
    };
    use crate::repository::entity::provider_tokens;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use chrono::NaiveDateTime;
    use iam_domain::entity::provider::{Provider, ProviderTokens};
    use uuid::Uuid;

    #[test]
    fn active_model_helpers_seal_update_and_open_domain_tokens() {
        let user_id = Uuid::new_v4();
        let provider = Provider::parse_slug("github").expect("github");
        let acc_init = format!("fixture-a-{}", Uuid::new_v4());
        let ref_init = format!("fixture-r-{}", Uuid::new_v4());
        let acc_next = format!("fixture-n-{}", Uuid::new_v4());
        let tokens = ProviderTokens {
            access_token: acc_init.clone(),
            refresh_token: Some(ref_init.clone()),
            expires_in: Some(3600),
        };
        let active = build_active_model(user_id, &provider, "ext-1".into(), &tokens, Some(3600))
            .expect("build");
        let row = provider_tokens::Model {
            id: 1,
            user_id,
            provider: "github".into(),
            provider_user_id: "ext-1".into(),
            access_token: active.access_token.unwrap(),
            work_connection_id: None,
            refresh_token: active.refresh_token.unwrap(),
            expires_in: Some(3600),
            created_at: NaiveDateTime::default(),
            updated_at: NaiveDateTime::default(),
        };
        let opened = model_to_domain(&row).expect("open").expect("some");
        assert_eq!(opened.access_token, acc_init);
        assert_eq!(opened.refresh_token.as_deref(), Some(ref_init.as_str()));

        let updated_tokens = ProviderTokens {
            access_token: acc_next.clone(),
            refresh_token: None,
            expires_in: Some(900),
        };
        let updated = apply_sealed_tokens(row.clone(), "ext-2".into(), &updated_tokens, Some(900))
            .expect("apply");
        let mut next_row = row;
        next_row.access_token = updated.access_token.unwrap();
        next_row.refresh_token = updated.refresh_token.unwrap();
        next_row.expires_in = Some(900);
        let opened_next = model_to_domain(&next_row)
            .expect("open next")
            .expect("some");
        assert_eq!(opened_next.access_token, acc_next);
        assert!(opened_next.refresh_token.is_none());

        next_row.access_token = None;
        assert!(model_to_domain(&next_row).expect("none").is_none());
    }

    #[test]
    fn sealed_token_roundtrips_and_rejects_tampering_or_malformed_ciphertext() {
        let key = [0x42_u8; 32];
        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let sealed = seal_token_with_key(&key, user_a, "github", "gho_secret_token").expect("seal");
        assert!(sealed.starts_with(PREFIX));
        assert!(!sealed.contains("gho_secret_token"));

        let body = sealed.strip_prefix(PREFIX).expect("prefix");
        let recovered = open_token_with_key(&key, user_a, "github", body).expect("open");
        assert_eq!(recovered, "gho_secret_token");

        assert!(open_token_with_key(&key, user_b, "github", body).is_err());
        assert!(open_token_with_key(&key, user_a, "gitlab", body).is_err());
        assert!(open_token_with_key(&key, user_a, "github", "not!valid!base64").is_err());
        assert!(open_token_with_key(&key, user_a, "github", &STANDARD.encode([0_u8; 8])).is_err());
    }

    #[test]
    fn pair_helpers_and_hardened_plaintext_policy_behave_as_expected() {
        let user = Uuid::new_v4();
        let (access, refresh) =
            seal_token_pair(user, "github", "acc-1", Some("ref-1")).expect("seal pair");
        assert!(access.starts_with(PREFIX));
        assert!(refresh.as_deref().is_some_and(|s| s.starts_with(PREFIX)));

        let opened = open_token_pair(user, "github", Some(&access), refresh.as_deref())
            .expect("open pair")
            .expect("some");
        assert_eq!(opened, ("acc-1".to_owned(), Some("ref-1".to_owned())));
        assert!(open_token_pair(user, "github", None, None)
            .expect("none")
            .is_none());

        let one = seal_token(user, "github", "solo").expect("seal");
        assert_eq!(open_token(user, "github", &one).expect("open"), "solo");
        assert_eq!(
            open_token_with_policy(user, "github", "legacy-plain", false).expect("dev plain"),
            "legacy-plain"
        );
        assert!(open_token_with_policy(user, "github", "legacy-plain", true).is_err());
    }

    #[test]
    fn key_resolution_and_decoding_cover_file_env_and_hardened_fail_closed() {
        let raw = [0x11_u8; 32];
        assert_eq!(*decode_key_material(&raw).expect("raw 32"), raw);

        let hex_key = "ab".repeat(32);
        assert_eq!(
            *decode_key_material(hex_key.as_bytes()).expect("hex 64"),
            [0xab_u8; 32]
        );
        assert!(decode_key_material(b"too-short").is_err());
        assert!(decode_key_material("zz".repeat(32).as_bytes()).is_err());
        assert!(decode_key_material(&[0xff_u8; 10]).is_err());

        let file = tempfile::NamedTempFile::new().expect("tmp");
        std::fs::write(file.path(), &hex_key).expect("write");
        let path_str = file.path().to_str().expect("path");
        assert_eq!(*read_key_file(file.path()).expect("read"), [0xab_u8; 32]);
        assert_eq!(
            *resolve_key_from(Some(path_str), None, true).expect("from file"),
            [0xab_u8; 32]
        );
        assert_eq!(
            *resolve_key_from(Some("  "), Some(&hex_key), true).expect("from env"),
            [0xab_u8; 32]
        );
        assert!(resolve_key_from(None, None, true).is_err());
        assert!(resolve_key_from(None, None, false).is_ok());
        assert!(read_key_file(std::path::Path::new("nonexistent-key-file.bin")).is_err());
    }
}
