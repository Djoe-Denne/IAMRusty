//! External authentication and issuance contracts.

use super::{Connection, Failure};
use async_trait::async_trait;

pub mod repository;

/// Result of starting a service-provider-initiated SAML login.
pub struct Redirect {
    /// Trusted identity provider URL.
    pub location: String,
    /// Private request correlation data.
    pub pending: String,
}

/// Protocol response submitted to the matching endpoint only.
pub enum Evidence {
    /// Directory credentials, used only while binding.
    Directory(String, String),
    /// Signed SAML POST from the upstream identity provider.
    Assertion {
        /// Raw form value passed to the SAML verifier.
        response: String,
        /// Non-secret browser attempt selector returned by the identity provider.
        relay_state: String,
    },
}

/// Authentication methods never grant roles or mutate a platform account.
#[async_trait]
pub trait Authenticator: Send + Sync {
    /// Begin the upstream request with a non-authorizing browser selector.
    ///
    /// # Errors
    /// Refuses to start if a protocol request cannot be prepared.
    async fn start(&self, selector: &str) -> Result<Option<Redirect>, Failure>;

    /// # Errors
    /// Refuses invalid, expired or uncorrelated proof and unavailable peers.
    async fn authenticate(
        &self,
        pending: Option<String>,
        evidence: Evidence,
    ) -> Result<String, Failure>;
}

/// Private OIDC issuer scoped to a single configured client.
#[async_trait]
pub trait Signer: Send + Sync {
    /// Published public key set, encoded as JSON.
    fn jwks(&self) -> &str;

    /// # Errors
    /// Returns a closed failure if signing cannot complete.
    async fn sign(
        &self,
        connection: &Connection,
        subject: String,
        nonce: String,
        access: String,
    ) -> Result<String, Failure>;
}
