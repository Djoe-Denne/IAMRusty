//! OIDC evidence with one dedicated signing key per connection.

use crate::CpuBudget;
use async_trait::async_trait;
use chrono::{Duration, Utc};
use openidconnect::{
    core::{
        CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
        CoreRsaPrivateSigningKey,
    },
    AccessToken, Audience, EmptyAdditionalClaims, IssuerUrl, JsonWebKeyId, Nonce,
    PrivateSigningKey, StandardClaims, SubjectIdentifier,
};
use rsa::{
    pkcs1::EncodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, LineEnding},
    traits::PublicKeyParts,
    PrivateKey,
};
use std::sync::Arc;
use work_connect_domain::{digest, port::Signer, Connection, Failure};

/// The service only exposes the public verification key.
pub struct Issuer {
    key: Arc<CoreRsaPrivateSigningKey>,
    public: String,
    cpu: CpuBudget,
}

impl Issuer {
    /// # Errors
    /// Refuses invalid PEM and keys smaller than 2048 bits.
    pub fn new(pem: &str, cpu: CpuBudget) -> Result<Self, Failure> {
        // The workspace OIDC implementation reads PKCS#1 only. Keep the
        // operator-facing format PKCS#8 and convert only in memory.
        let private = PrivateKey::from_pkcs8_pem(pem).map_err(|_| Failure::Denied)?;
        if private.n().bit_width() < 2048 {
            return Err(Failure::Denied);
        }
        let pkcs1 = private
            .to_pkcs1_pem(LineEnding::LF)
            .map_err(|_| Failure::Denied)?;
        let raw = CoreRsaPrivateSigningKey::from_pem(&pkcs1, None).map_err(|_| Failure::Denied)?;
        let public =
            serde_json::to_value(raw.as_verification_key()).map_err(|_| Failure::Unavailable)?;
        let modulus = public["n"]
            .as_str()
            .filter(|n| n.len() >= 342)
            .ok_or(Failure::Denied)?;
        let key =
            CoreRsaPrivateSigningKey::from_pem(&pkcs1, Some(JsonWebKeyId::new(digest(modulus))))
                .map_err(|_| Failure::Denied)?;
        let keys = CoreJsonWebKeySet::new(vec![key.as_verification_key()]);
        let public = serde_json::to_string(&keys).map_err(|_| Failure::Unavailable)?;
        Ok(Self {
            key: Arc::new(key),
            public,
            cpu,
        })
    }
}

#[async_trait]
impl Signer for Issuer {
    fn jwks(&self) -> &str {
        &self.public
    }

    async fn sign(
        &self,
        connection: &Connection,
        subject: String,
        nonce: String,
        access: String,
    ) -> Result<String, Failure> {
        let key = self.key.clone();
        let issuer = IssuerUrl::new(connection.issuer.clone()).map_err(|_| Failure::Unavailable)?;
        let audience = Audience::new(connection.client_id.clone());
        self.cpu
            .run(move || {
                let now = Utc::now();
                let claims = CoreIdTokenClaims::new(
                    issuer,
                    vec![audience],
                    now + Duration::seconds(60),
                    now,
                    StandardClaims::new(SubjectIdentifier::new(subject)),
                    EmptyAdditionalClaims {},
                )
                .set_nonce(Some(Nonce::new(nonce)));
                CoreIdToken::new(
                    claims,
                    &*key,
                    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
                    Some(&AccessToken::new(access)),
                    None,
                )
                .map(|token| token.to_string())
                .map_err(|_| Failure::Unavailable)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Connection, CoreIdToken, Issuer, IssuerUrl, LineEnding, Nonce, PrivateKey, Signer,
    };
    use openidconnect::{core::CoreIdTokenVerifier, ClientId};
    use rand_10::{rngs::StdRng, SeedableRng};
    use rsa::pkcs8::EncodePrivateKey;
    use uuid::Uuid;

    #[tokio::test]
    async fn operator_key_issues_oidc_evidence_only_for_the_configured_client(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let key = PrivateKey::new(&mut StdRng::seed_from_u64(419), 2048)?;
        let pem = key.to_pkcs8_pem(LineEnding::LF)?;
        let signer = Issuer::new(&pem, crate::CpuBudget::default())?;
        let client = Connection {
            issuer: "https://work.example.org/work-connect/north".into(),
            organization: Uuid::from_u128(1),
            client_id: "north".into(),
            redirect_uri: "https://work.example.org/callback".into(),
            test_redirect_uri: None,
            signup_redirect_uri: None,
        };
        let nonce = Nonce::new_random_len(32);
        let encoded = signer
            .sign(
                &client,
                "subject".into(),
                nonce.secret().clone(),
                "access".into(),
            )
            .await?;
        let token: CoreIdToken = encoded.parse().map_err(|_| "invalid ID token")?;
        let verifier = |name: &str| -> Result<_, Box<dyn std::error::Error>> {
            Ok(CoreIdTokenVerifier::new_public_client(
                ClientId::new(name.into()),
                IssuerUrl::new(client.issuer.clone())?,
                serde_json::from_str(signer.jwks())?,
            ))
        };
        assert!(token.claims(&verifier("north")?, &nonce).is_ok());
        assert!(token.claims(&verifier("south")?, &nonce).is_err());
        assert!(token
            .claims(&verifier("north")?, &Nonce::new_random_len(32))
            .is_err());
        Ok(())
    }
}
