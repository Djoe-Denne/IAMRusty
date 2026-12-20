//! Identity and authorization-code invariants for `WorkConnect`.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub mod port;
pub mod provisioning;

/// Closed failure categories, with no protocol payload or credential details.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Failure {
    /// Input or upstream authentication rejected.
    #[error("request denied")]
    Denied,
    /// The relying party failed authentication before code redemption.
    #[error("client authentication failed")]
    InvalidClient,
    /// A bounded dependency or local resource is unavailable.
    #[error("service unavailable")]
    Unavailable,
}

/// One configured, immutable relying party.
pub struct Connection {
    /// Organization authority, distinct from a platform account.
    pub organization: Uuid,
    /// Exact OIDC issuer, including the connection path.
    pub issuer: String,
    /// Registered `OAuthConnect` client.
    pub client_id: String,
    /// Registered IAM callback.
    pub redirect_uri: String,
    /// Optional exact callback for the administrator's LDAP verification.
    pub test_redirect_uri: Option<String>,
    /// Optional exact callback for enterprise LDAP Signup.
    pub signup_redirect_uri: Option<String>,
}

/// Parameters held for a single browser authorization.
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    /// Registered client.
    pub client_id: String,
    /// Callback to match exactly.
    pub redirect_uri: String,
    /// Only the code flow is supported.
    pub response_type: String,
    /// Requested claim set.
    pub scope: String,
    /// Opaque IAM correlation.
    pub state: String,
    /// ID token binding.
    pub nonce: String,
    /// PKCE digest.
    pub code_challenge: String,
    /// PKCE transformation.
    pub code_challenge_method: String,
}

impl Connection {
    /// A callback must match one of the registered URI strings exactly.
    #[must_use]
    pub fn allows_callback(&self, uri: &str) -> bool {
        uri == self.redirect_uri
            || self.test_redirect_uri.as_deref() == Some(uri)
            || (self.test_redirect_uri.is_some()
                && self.signup_redirect_uri.as_deref() == Some(uri))
    }

    /// Whether this request can start a login on the connection.
    #[must_use]
    pub fn accepts(&self, request: &Authorization) -> bool {
        request.client_id == self.client_id
            && self.allows_callback(&request.redirect_uri)
            && request.response_type == "code"
            && request.scope == "openid"
            && valid_state(&request.state)
            && is_digest(&request.nonce)
            && is_digest(&request.code_challenge)
            && request.code_challenge_method == "S256"
    }

    /// Map an upstream stable identifier to a connection-local subject.
    #[must_use]
    pub fn subject(&self, stable_id: &str) -> String {
        provider_subject(self.organization, &self.issuer, stable_id)
    }
}

/// One subject derivation for interactive sign-in and sealed directory evidence.
#[must_use]
pub fn provider_subject(organization: Uuid, issuer: &str, stable_id: &str) -> String {
    digest(&format!("{organization}:{}:{stable_id}", digest(issuer)))
}

impl Authorization {
    /// Match the S256 proof at the back-channel exchange.
    #[must_use]
    pub fn matches_verifier(&self, verifier: &str) -> bool {
        (43..=128).contains(&verifier.len())
            && verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            && bool::from(
                digest(verifier)
                    .as_bytes()
                    .ct_eq(self.code_challenge.as_bytes()),
            )
    }
}

/// Base64url SHA-256 digest.
#[must_use]
pub fn digest(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}

/// State admitted to start a login: non-empty visible ASCII, at most 512 bytes.
///
/// This is the local admission policy only. A present state rejected here is
/// still echoed exactly in the OAuth error redirect (RFC 6749 §4.1.2.1).
#[must_use]
pub fn valid_state(state: &str) -> bool {
    !state.is_empty() && state.len() <= 512 && state.bytes().all(|b| b.is_ascii_graphic())
}

/// Canonical unpadded 256-bit value.
#[must_use]
pub fn is_digest(value: &str) -> bool {
    value.len() == 43
        && URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 32)
}

/// Server-side state; only random references cross the browser boundary.
#[derive(Serialize, Deserialize)]
pub enum Transaction {
    /// Awaiting an upstream proof.
    Pending {
        /// Validated relying party parameters.
        request: Authorization,
        /// Correlation data for SP-initiated SSO, absent for LDAP.
        saml: Option<String>,
    },
    /// Redeemable once by the configured client.
    Approved {
        /// Original approved parameters.
        request: Authorization,
        /// Connection-specific opaque subject.
        subject: String,
    },
}

#[cfg(test)]
mod tests;
