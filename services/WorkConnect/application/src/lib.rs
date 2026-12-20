//! Authorization journeys for a single immutable enterprise connection.

pub mod command;

pub use command::WorkConnectMetrics;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{sync::Semaphore, time::timeout};
use url::Url;
use work_connect_domain::{
    digest, is_digest,
    port::{repository::TransactionRepository, Authenticator, Evidence, Signer},
    valid_state, Authorization, Connection, Failure, Transaction,
};

/// One connection and its dedicated protocol clients.
pub struct Bridge {
    client: Connection,
    secret_hash: String,
    upstream: Arc<dyn Authenticator>,
    store: Arc<dyn TransactionRepository>,
    signer: Arc<dyn Signer>,
    capacity: Semaphore,
}

/// Private browser reference and the next step.
pub struct Begin {
    /// Opaque correlation cookie, never an identity.
    pub handle: String,
    /// SAML redirect or, if absent, local LDAP form.
    pub location: Option<String>,
    /// Exact registered callback accepted for this transaction, without state or code.
    pub callback: String,
}

/// Authorization-start rejection, closed over protocol meaning.
///
/// `Redirect` carries the registered callback with OAuth error parameters
/// (RFC 6749 §4.1.2.1). It is built only for the exact registered
/// client/callback pair; every other rejection is `Denied` and must not redirect.
#[derive(Debug)]
pub enum BeginFailure {
    /// Invalid request that must not redirect to an unvalidated target.
    Denied,
    /// Redirect to the registered callback with `error` (and valid `state`).
    Redirect(Url),
    /// Bounded dependency or local resource unavailable.
    Unavailable,
}

/// Opening an authorization either starts a browser transaction or ends in a
/// protocol error redirect to the registered callback.
pub enum BeginOutcome {
    /// Browser transaction started.
    Started(Begin),
    /// Error redirect to the registered callback.
    Redirect(Url),
}

impl From<Failure> for BeginFailure {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Unavailable => Self::Unavailable,
            Failure::Denied | Failure::InvalidClient => Self::Denied,
        }
    }
}

/// Evidence for the registered relying party only.
pub struct Tokens {
    /// Signed identity evidence.
    pub id_token: String,
    /// Opaque, no platform audience or scopes.
    pub access_token: String,
}

fn random() -> Result<String, Failure> {
    let mut buffer = [0; 32];
    OsRng
        .try_fill_bytes(&mut buffer)
        .map_err(|_| Failure::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

impl Bridge {
    /// Compose one isolated authority; hold only a digest of the random secret.
    pub fn new(
        client: Connection,
        secret: &str,
        upstream: Arc<dyn Authenticator>,
        store: Arc<dyn TransactionRepository>,
        signer: Arc<dyn Signer>,
    ) -> Self {
        Self {
            client,
            secret_hash: digest(secret),
            upstream,
            store,
            signer,
            capacity: Semaphore::new(16),
        }
    }

    /// Exact external issuer.
    pub fn issuer(&self) -> &str {
        &self.client.issuer
    }

    /// Only public material is available here.
    pub fn jwks(&self) -> &str {
        self.signer.jwks()
    }

    fn key(&self, phase: &str, reference: &str) -> String {
        self.client.subject(&format!("{phase}:{reference}"))
    }

    fn code_key(&self, callback: &str, code: &str) -> String {
        // A wrong registered callback must not consume the other flow's code.
        let phase = if self.client.test_redirect_uri.as_deref() == Some(callback) {
            "test-code"
        } else if self.client.signup_redirect_uri.as_deref() == Some(callback) {
            "signup-code"
        } else {
            "code"
        };
        self.key(phase, code)
    }

    /// # Errors
    /// Refuse invalid requests before contacting a provider or writing state.
    /// A request rejected only after its exact registered client and callback
    /// match yields the RFC 6749 §4.1.2.1 error redirect instead.
    async fn begin(&self, request: Authorization) -> Result<Begin, BeginFailure> {
        if !self.client.accepts(&request) {
            return self
                .authorize_rejection(&request)
                .map_or(Err(BeginFailure::Denied), |url| {
                    Err(BeginFailure::Redirect(url))
                });
        }
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| BeginFailure::Unavailable)?;
        let handle = random()?;
        let (location, saml) = match self.upstream.start(&digest(&handle)).await? {
            None => (None, None),
            Some(start) => (Some(start.location), Some(start.pending)),
        };
        // `accepts` matched the entire URI against this client's registration.
        let callback = request.redirect_uri.clone();
        self.store
            .insert(
                &self.key("browser", &handle),
                Transaction::Pending { request, saml },
            )
            .await?;
        Ok(Begin {
            handle,
            location,
            callback,
        })
    }

    /// RFC 6749 §4.1.2.1 error redirect target for a parsed request whose exact
    /// registered client and callback already match. Simultaneous-failure precedence
    /// is an implementation choice (the specification defines each code but no
    /// order): method-level response type first, then scope, then malformed
    /// state/nonce/PKCE values. `None` means the
    /// caller must inform without redirecting. The exact received state is echoed
    /// whenever present in the parsed request (RFC 6749 §4.1.2.1), including values
    /// rejected at admission.
    fn authorize_rejection(&self, request: &Authorization) -> Option<Url> {
        if request.client_id != self.client.client_id
            || !self.client.allows_callback(&request.redirect_uri)
        {
            return None;
        }
        let error = if request.response_type != "code" {
            "unsupported_response_type"
        } else if request.scope != "openid" {
            "invalid_scope"
        } else if !valid_state(&request.state)
            || !is_digest(&request.nonce)
            || !is_digest(&request.code_challenge)
            || request.code_challenge_method != "S256"
        {
            "invalid_request"
        } else {
            return None;
        };
        let mut target = Url::parse(&request.redirect_uri).ok()?;
        target
            .query_pairs_mut()
            .append_pair("state", &request.state);
        target.query_pairs_mut().append_pair("error", error);
        Some(target)
    }

    /// Consume the browser correlation before any external authentication.
    ///
    /// # Errors
    /// A missing or mismatched transaction never produces a code.
    async fn finish(&self, handle: &str, evidence: Option<Evidence>) -> Result<Url, Failure> {
        if !is_digest(handle) {
            return Err(Failure::Denied);
        }
        if matches!(&evidence, Some(Evidence::Assertion { relay_state, .. }) if *relay_state != digest(handle))
        {
            return Err(Failure::Denied);
        }
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Failure::Unavailable)?;
        let Transaction::Pending { request, saml } =
            self.store.take(&self.key("browser", handle)).await?
        else {
            return Err(Failure::Denied);
        };
        if !self.client.accepts(&request) {
            return Err(Failure::Denied);
        }
        let mut target = Url::parse(&request.redirect_uri).map_err(|_| Failure::Unavailable)?;
        target
            .query_pairs_mut()
            .append_pair("state", &request.state);
        let Some(proof) = evidence else {
            return Ok(denied(target));
        };
        if matches!(&proof, Evidence::Assertion { .. }) != saml.is_some() {
            return Err(Failure::Denied);
        }
        let identity = timeout(
            Duration::from_secs(8),
            self.upstream.authenticate(saml, proof),
        )
        .await
        .map_err(|_| Failure::Unavailable)?;
        let stable = match identity {
            Ok(value) if !value.trim().is_empty() => value,
            Ok(_) | Err(Failure::Denied) => return Ok(denied(target)),
            Err(error) => return Err(error),
        };
        let code = random()?;
        let subject = self.client.subject(&stable);
        self.store
            .insert(
                &self.code_key(&request.redirect_uri, &code),
                Transaction::Approved { request, subject },
            )
            .await?;
        target.query_pairs_mut().append_pair("code", &code);
        Ok(target)
    }

    /// # Errors
    /// Require client authentication before atomic consumption and PKCE verification.
    async fn redeem(
        &self,
        id: &str,
        secret: &str,
        callback: &str,
        code: &str,
        verifier: &str,
    ) -> Result<Tokens, Failure> {
        let valid_secret = digest(secret).as_bytes().ct_eq(self.secret_hash.as_bytes());
        if id != self.client.client_id || !bool::from(valid_secret) {
            return Err(Failure::InvalidClient);
        }
        if !self.client.allows_callback(callback) || !is_digest(code) {
            return Err(Failure::Denied);
        }
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Failure::Unavailable)?;
        let Transaction::Approved { request, subject } =
            self.store.take(&self.code_key(callback, code)).await?
        else {
            return Err(Failure::Denied);
        };
        if request.redirect_uri != callback
            || !self.client.accepts(&request)
            || !request.matches_verifier(verifier)
        {
            return Err(Failure::Denied);
        }
        let access_token = random()?;
        let id_token = self
            .signer
            .sign(&self.client, subject, request.nonce, access_token.clone())
            .await?;
        Ok(Tokens {
            id_token,
            access_token,
        })
    }
}

fn denied(mut target: Url) -> Url {
    target
        .query_pairs_mut()
        .append_pair("error", "access_denied");
    target
}

#[cfg(test)]
mod tests;
