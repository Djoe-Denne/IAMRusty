//! Authorization journeys for a single immutable enterprise connection.

pub mod command;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{sync::Semaphore, time::timeout};
use url::Url;
use work_connect_domain::{
    digest, is_digest,
    port::{repository::TransactionRepository, Authenticator, Evidence, Signer},
    Authorization, Connection, Failure, Transaction,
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

    /// # Errors
    /// Refuse invalid requests before contacting a provider or writing state.
    async fn begin(&self, request: Authorization) -> Result<Begin, Failure> {
        if !self.client.accepts(&request) {
            return Err(Failure::Denied);
        }
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Failure::Unavailable)?;
        let handle = random()?;
        let (location, saml) = match self.upstream.start().await? {
            None => (None, None),
            Some(start) => (Some(start.location), Some(start.pending)),
        };
        self.store
            .insert(
                &self.key("browser", &handle),
                Transaction::Pending { request, saml },
            )
            .await?;
        Ok(Begin { handle, location })
    }

    /// Consume the browser correlation before any external authentication.
    ///
    /// # Errors
    /// A missing or mismatched transaction never produces a code.
    async fn finish(&self, handle: &str, evidence: Option<Evidence>) -> Result<Url, Failure> {
        if !is_digest(handle) {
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
        let mut target = Url::parse(&self.client.redirect_uri).map_err(|_| Failure::Unavailable)?;
        target
            .query_pairs_mut()
            .append_pair("state", &request.state);
        let Some(proof) = evidence else {
            return Ok(denied(target));
        };
        if matches!(&proof, Evidence::Assertion(_)) != saml.is_some() {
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
                &self.key("code", &code),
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
        if callback != self.client.redirect_uri || !is_digest(code) {
            return Err(Failure::Denied);
        }
        let _slot = self
            .capacity
            .try_acquire()
            .map_err(|_| Failure::Unavailable)?;
        let Transaction::Approved { request, subject } =
            self.store.take(&self.key("code", code)).await?
        else {
            return Err(Failure::Denied);
        };
        if !self.client.accepts(&request) || !request.matches_verifier(verifier) {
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
