//! Browser session references are opaque; only their digest reaches admission storage.

use crate::{canonical_decode, BrowserProofError};
use sha2::{Digest, Sha256};

/// Host-bound cookie carrying an established session reference.
pub const SESSION_COOKIE: &str = "__Host-oodhive_session";

/// Trusted Check response header, stripped from every incoming client request.
pub const ADMITTED_BROWSER_SESSION: &str = "x-principal-browser-session";

/// Check the exact cookie value format and hash the encoded bytes used by IAM.
///
/// # Errors
/// Returns a redacted error for noncanonical or incorrectly sized references.
pub fn session_digest(reference: &str) -> Result<[u8; 32], BrowserProofError> {
    if reference.len() != 43 || canonical_decode(reference)?.len() != 32 {
        return Err(BrowserProofError);
    }
    Ok(Sha256::digest(reference.as_bytes()).into())
}
