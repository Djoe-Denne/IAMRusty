//! Closed ADR-0415 JOSE profile, separate from platform access-token validation.
//!
//! Signature validation is not authorization. Callers must select the proof
//! context and key from trusted state, atomically consume the challenge once,
//! and recheck the final admission fences.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use challenge::{ChallengeKey, SessionBinding, VerifiedChallenge};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub mod challenge;
#[cfg(test)]
mod challenge_tests;
pub mod reference;
#[cfg(feature = "postgres-replay")]
pub mod replay;
pub mod step_up;

/// Generic and redacted: never attach proof, nonce, JWK or library errors.
#[derive(Debug, Error)]
#[error("Browser proof unavailable")]
pub struct BrowserProofError;

/// Public key only. Strict deserialization also rejects duplicate/private fields.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "PublicKeyInput")]
pub struct BrowserPublicKey {
    // Field order is the RFC 7638 canonical thumbprint order.
    crv: String,
    kty: String,
    x: String,
    y: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicKeyInput {
    crv: String,
    kty: String,
    x: String,
    y: String,
    // Exportability is public metadata, never remote key attestation.
    #[serde(rename = "ext")]
    _ext: Option<bool>,
    key_ops: Option<Vec<String>>,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
}

impl TryFrom<PublicKeyInput> for BrowserPublicKey {
    type Error = BrowserProofError;

    fn try_from(input: PublicKeyInput) -> Result<Self, Self::Error> {
        if input.alg.as_deref().is_some_and(|alg| alg != "ES256")
            || input.usage.as_deref().is_some_and(|usage| usage != "sig")
            || input
                .key_ops
                .as_ref()
                .is_some_and(|ops| ops.len() != 1 || ops[0] != "verify")
        {
            return Err(BrowserProofError);
        }
        let key = Self {
            crv: input.crv,
            kty: input.kty,
            x: input.x,
            y: input.y,
        };
        key.validate()?;
        Ok(key)
    }
}

impl BrowserPublicKey {
    /// Normalize a public P-256 JWK, including public `WebCrypto` metadata.
    ///
    /// # Errors
    /// Rejects oversized, noncanonical, private or unsupported key material.
    pub fn parse(json: &str) -> Result<Self, BrowserProofError> {
        if json.len() > 2048 {
            return Err(BrowserProofError);
        }
        let key: Self = serde_json::from_str(json).map_err(|_| BrowserProofError)?;
        key.validate()?;
        Ok(key)
    }

    fn validate(&self) -> Result<(), BrowserProofError> {
        if self.kty != "EC" || self.crv != "P-256" {
            return Err(BrowserProofError);
        }
        for coordinate in [&self.x, &self.y] {
            if canonical_decode(coordinate)?.len() != 32 {
                return Err(BrowserProofError);
            }
        }
        Ok(())
    }

    /// A public identifier only, never an authentication capability.
    ///
    /// # Errors
    /// Returns a redacted error if serialization fails.
    pub fn thumbprint(&self) -> Result<String, BrowserProofError> {
        Ok(URL_SAFE_NO_PAD.encode(self.thumbprint_digest()?))
    }

    /// The raw RFC 7638 thumbprint for binary challenge bindings.
    ///
    /// # Errors
    /// Returns a redacted error if serialization fails.
    pub fn thumbprint_digest(&self) -> Result<[u8; 32], BrowserProofError> {
        let canonical = serde_json::to_vec(self).map_err(|_| BrowserProofError)?;
        Ok(Sha256::digest(canonical).into())
    }

    /// Public-only persistence representation.
    ///
    /// # Errors
    /// Returns a redacted error if serialization fails.
    pub fn to_json(&self) -> Result<String, BrowserProofError> {
        serde_json::to_string(self).map_err(|_| BrowserProofError)
    }
}

/// Immutable pending-flow nonce context loaded from the authoritative writer.
pub struct BrowserProofContext<'a> {
    /// Actual HTTP method.
    pub method: &'a str,
    /// Canonical target URI.
    pub uri: &'a str,
    /// Digest of the nonce issued by the writer.
    pub nonce_hash: &'a [u8; 32],
    /// Inclusive issue time.
    pub issued_at: DateTime<Utc>,
    /// Exclusive deadline.
    pub expires_at: DateTime<Utc>,
    /// Current server time.
    pub now: DateTime<Utc>,
}

/// Possession only. No user identity or authorization can be extracted from it.
pub struct VerifiedBrowserProof {
    nonce_hash: [u8; 32],
}

impl VerifiedBrowserProof {
    /// The caller must atomically consume this hash in the bound nonce row.
    #[must_use]
    pub const fn nonce_hash(&self) -> &[u8; 32] {
        &self.nonce_hash
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofHeader {
    typ: String,
    alg: String,
    jwk: Box<serde_json::value::RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofClaims {
    htm: String,
    htu: String,
    // The server-issued challenge, not the client clock, controls freshness.
    #[serde(rename = "iat")]
    _iat: u64,
    jti: String,
    nonce: String,
    /// Optional base64url no-pad `SHA-256(body)` binding required on mutating requests (STORY-039.01 E1).
    #[serde(default)]
    payload_hash: Option<String>,
}

/// Compute the canonical base64url (no padding) `SHA-256` digest of raw HTTP request body bytes.
#[must_use]
pub fn sha256_body_claim(body: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(body))
}

/// Return `true` for HTTP methods whose `DPoP` proofs must bind `payload_hash` and consume replay `jti`.
#[must_use]
pub fn is_mutating_method(method: &str) -> bool {
    matches!(method, "POST" | "PUT" | "PATCH" | "DELETE")
}

/// Return `true` when the request method requires an atomic replay-ledger write (`0` writes on `GET`/`HEAD`).
#[must_use]
pub fn requires_replay_ledger_write(method: &str) -> bool {
    is_mutating_method(method)
}

/// Verify that a mutating request's `DPoP` compact JWS carries a `payload_hash`
/// matching `base64url(sha256(body))`.
///
/// Must always be paired with full signature + nonce verification over the same
/// `proof` string; this helper enforces body-digest binding at the HTTP boundary
/// before JSON deserialization.
///
/// # Errors
/// Rejects missing, malformed, or mismatched `payload_hash` claims on mutating methods.
pub fn verify_mutating_payload_hash_claim(
    proof: &str,
    method: &str,
    body: &[u8],
) -> Result<(), BrowserProofError> {
    if !is_mutating_method(method) {
        return Ok(());
    }
    if proof.len() > 8192 {
        return Err(BrowserProofError);
    }
    let mut segments = proof.split('.');
    let _header = segments.next().ok_or(BrowserProofError)?;
    let payload_b64 = segments.next().ok_or(BrowserProofError)?;
    let _sig = segments.next().ok_or(BrowserProofError)?;
    if segments.next().is_some() {
        return Err(BrowserProofError);
    }
    let payload_bytes = canonical_decode(payload_b64)?;
    let claims: ProofClaims =
        serde_json::from_slice(&payload_bytes).map_err(|_| BrowserProofError)?;
    let presented = claims.payload_hash.as_deref().ok_or(BrowserProofError)?;
    if canonical_decode(presented)?.len() != 32 {
        return Err(BrowserProofError);
    }
    let expected = sha256_body_claim(body);
    if !constant_time_eq(&expected, presented) {
        return Err(BrowserProofError);
    }
    Ok(())
}

fn canonical_decode(encoded: &str) -> Result<Vec<u8>, BrowserProofError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| BrowserProofError)?;
    if URL_SAFE_NO_PAD.encode(&bytes) != encoded {
        return Err(BrowserProofError);
    }
    Ok(bytes)
}

fn check_compact_header(proof: &str, expected: &BrowserPublicKey) -> Result<(), BrowserProofError> {
    if proof.len() > 8192 {
        return Err(BrowserProofError);
    }
    let mut segments = proof.split('.');
    let header = canonical_decode(segments.next().ok_or(BrowserProofError)?)?;
    let header: ProofHeader = serde_json::from_slice(&header).map_err(|_| BrowserProofError)?;
    let public_key = BrowserPublicKey::parse(header.jwk.get())?;
    let payload = canonical_decode(segments.next().ok_or(BrowserProofError)?)?;
    let signature = canonical_decode(segments.next().ok_or(BrowserProofError)?)?;
    if segments.next().is_some()
        || payload.is_empty()
        || signature.len() != 64
        || header.typ != "dpop+jwt"
        || header.alg != "ES256"
        || public_key != *expected
    {
        return Err(BrowserProofError);
    }
    Ok(())
}

/// Verify possession and nonce freshness without consuming or authorizing.
///
/// # Errors
/// Rejects malformed/altered/context-mismatched proofs with one redacted error.
/// Client `iat` is shape-checked only: writer nonce time is the freshness oracle.
pub fn verify_browser_proof(
    proof: &str,
    key: &BrowserPublicKey,
    context: &BrowserProofContext<'_>,
) -> Result<VerifiedBrowserProof, BrowserProofError> {
    if context.now < context.issued_at
        || context.now >= context.expires_at
        || context.expires_at <= context.issued_at
        || context.expires_at - context.issued_at > Duration::seconds(60)
    {
        return Err(BrowserProofError);
    }
    let nonce = signed_nonce(proof, key, context.method, context.uri, None)?;
    if canonical_decode(&nonce)?.len() != 32 {
        return Err(BrowserProofError);
    }
    let nonce_hash: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
    if nonce_hash != *context.nonce_hash {
        return Err(BrowserProofError);
    }
    Ok(VerifiedBrowserProof { nonce_hash })
}

/// Verify possession, nonce freshness, and mandatory `payload_hash = base64url(sha256(body))`
/// on mutating (`POST`/`PUT`/`PATCH`/`DELETE`) browser requests (STORY-039.01 E1).
///
/// # Errors
/// Rejects missing, malformed, or tampered `payload_hash` claims with one redacted error.
pub fn verify_mutating_browser_proof(
    proof: &str,
    key: &BrowserPublicKey,
    context: &BrowserProofContext<'_>,
    body: &[u8],
) -> Result<VerifiedBrowserProof, BrowserProofError> {
    if !is_mutating_method(context.method)
        || context.now < context.issued_at
        || context.now >= context.expires_at
        || context.expires_at <= context.issued_at
        || context.expires_at - context.issued_at > Duration::seconds(60)
    {
        return Err(BrowserProofError);
    }
    let expected_hash = sha256_body_claim(body);
    let nonce = signed_nonce(
        proof,
        key,
        context.method,
        context.uri,
        Some(expected_hash.as_str()),
    )?;
    if canonical_decode(&nonce)?.len() != 32 {
        return Err(BrowserProofError);
    }
    let nonce_hash: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
    if nonce_hash != *context.nonce_hash {
        return Err(BrowserProofError);
    }
    Ok(VerifiedBrowserProof { nonce_hash })
}

/// Verify an established session's signature and authenticated challenge together.
///
/// The returned challenge is proof of possession only. The caller must commit
/// replay consumption and check final admission fences before granting access.
///
/// # Errors
/// Returns a redacted error if the signature, key, challenge or binding is invalid.
pub fn verify_established_browser_proof(
    proof: &str,
    key: &BrowserPublicKey,
    challenge_key: &ChallengeKey,
    binding: &SessionBinding<'_>,
    now: DateTime<Utc>,
) -> Result<VerifiedChallenge, BrowserProofError> {
    if key.thumbprint_digest()? != *binding.key_thumbprint {
        return Err(BrowserProofError);
    }
    let nonce = signed_nonce(proof, key, binding.method, binding.uri, None)?;
    challenge_key.verify(binding, &nonce, now)
}

/// Verify an established mutating session proof bound to `sha256(body)` (`payload_hash`).
///
/// # Errors
/// Rejects non-mutating methods, missing/mismatched `payload_hash`, or invalid signatures/challenges.
pub fn verify_established_mutating_browser_proof(
    proof: &str,
    key: &BrowserPublicKey,
    challenge_key: &ChallengeKey,
    binding: &SessionBinding<'_>,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<VerifiedChallenge, BrowserProofError> {
    if !is_mutating_method(binding.method) || key.thumbprint_digest()? != *binding.key_thumbprint {
        return Err(BrowserProofError);
    }
    let expected_hash = sha256_body_claim(body);
    let nonce = signed_nonce(
        proof,
        key,
        binding.method,
        binding.uri,
        Some(expected_hash.as_str()),
    )?;
    challenge_key.verify(binding, &nonce, now)
}

fn signed_nonce(
    proof: &str,
    key: &BrowserPublicKey,
    method: &str,
    uri: &str,
    expected_payload_hash: Option<&str>,
) -> Result<String, BrowserProofError> {
    key.validate()?;
    check_compact_header(proof, key)?;
    let decoding_key =
        DecodingKey::from_ec_components(&key.x, &key.y).map_err(|_| BrowserProofError)?;
    let mut validation = Validation::new(Algorithm::ES256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    let claims = decode::<ProofClaims>(proof, &decoding_key, &validation)
        .map_err(|_| BrowserProofError)?
        .claims;
    if claims.htm != method
        || claims.htu != uri
        || claims.jti.len() < 16
        || claims.jti.len() > 128
        || !claims
            .jti
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(BrowserProofError);
    }
    match (expected_payload_hash, claims.payload_hash.as_deref()) {
        (Some(expected), Some(presented)) => {
            if canonical_decode(presented)?.len() != 32 || !constant_time_eq(expected, presented) {
                return Err(BrowserProofError);
            }
        }
        (Some(_), None) => return Err(BrowserProofError),
        (None, Some(_)) => {
            if !is_mutating_method(method) {
                return Err(BrowserProofError);
            }
        }
        (None, None) => {}
    }
    Ok(claims.nonce)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
#[path = "browser_proof_tests.rs"]
mod tests;
