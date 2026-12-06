//! Shared AEAD profile. Callers choose a fixed, versioned purpose, never user input.
use aws_lc_rs::{
    aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM},
    hkdf,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{de::DeserializeOwned, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

pub enum PreparationError {
    InvalidBinding,
    Unavailable,
}

pub fn derive_key(
    reference: &str,
    id: Uuid,
    purpose: &'static [u8],
) -> Result<Zeroizing<[u8; 32]>, PreparationError> {
    if reference.len() != 43 {
        return Err(PreparationError::InvalidBinding);
    }
    let input = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(reference)
            .map_err(|_| PreparationError::InvalidBinding)?,
    );
    if input.len() != 32 || URL_SAFE_NO_PAD.encode(&*input) != reference {
        return Err(PreparationError::InvalidBinding);
    }
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, id.as_bytes());
    let prk = salt.extract(&input);
    let info = [purpose];
    let mut output = Zeroizing::new([0_u8; 32]);
    prk.expand(&info, &AES_256_GCM)
        .map_err(|_| PreparationError::Unavailable)?
        .fill(output.as_mut())
        .map_err(|_| PreparationError::Unavailable)?;
    Ok(output)
}

pub fn seal<T: Serialize>(key: &[u8], id: Uuid, value: &T) -> Result<Vec<u8>, PreparationError> {
    let mut payload =
        Zeroizing::new(serde_json::to_vec(value).map_err(|_| PreparationError::Unavailable)?);
    let cipher =
        RandomizedNonceKey::new(&AES_256_GCM, key).map_err(|_| PreparationError::Unavailable)?;
    let nonce = cipher
        .seal_in_place_append_tag(Aad::from(id.as_bytes()), &mut *payload)
        .map_err(|_| PreparationError::Unavailable)?;
    let mut sealed = nonce.as_ref().to_vec();
    sealed.extend_from_slice(&payload);
    Ok(sealed)
}

pub fn open<T: DeserializeOwned>(
    key: &[u8],
    id: Uuid,
    sealed: &[u8],
) -> Result<T, PreparationError> {
    let (nonce, ciphertext) = sealed
        .split_at_checked(12)
        .ok_or(PreparationError::Unavailable)?;
    let nonce =
        Nonce::try_assume_unique_for_key(nonce).map_err(|_| PreparationError::Unavailable)?;
    let cipher =
        RandomizedNonceKey::new(&AES_256_GCM, key).map_err(|_| PreparationError::Unavailable)?;
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    serde_json::from_slice(
        cipher
            .open_in_place(nonce, Aad::from(id.as_bytes()), &mut plaintext)
            .map_err(|_| PreparationError::Unavailable)?,
    )
    .map_err(|_| PreparationError::Unavailable)
}
