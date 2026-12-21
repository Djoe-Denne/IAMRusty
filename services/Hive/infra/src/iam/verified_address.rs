//! A private, request-bound IAM decision. No address or principal in the URL.

use super::directory_enrollment::read_local_file;
use async_trait::async_trait;
use hive_configuration::VerifiedAddressConfig;
use hive_domain::port::invitation::{VerificationUnavailable, VerifiedAddress};
use reqwest::{redirect::Policy, Client, Identity, StatusCode, Url};
use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

const PATH: &str = "/iam/internal/verified-address/v1/check";
const PEM_LIMIT: u64 = 64 * 1024;
const MAX_REPLY: usize = 256;

pub struct HttpVerifiedAddress {
    client: Client,
    endpoint: Url,
}

#[derive(Serialize)]
struct Check<'a> {
    challenge: Uuid,
    issuer: &'a str,
    subject: Uuid,
    address: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    challenge: Uuid,
    verified: bool,
}

impl HttpVerifiedAddress {
    /// # Errors
    /// Refuses untrusted origins, missing CA material and invalid client identities.
    pub fn from_config(config: &VerifiedAddressConfig) -> Result<Self, &'static str> {
        let authority = config
            .origin
            .strip_prefix("https://")
            .and_then(|tail| tail.split('/').next())
            .unwrap_or_default();
        let mut endpoint =
            Url::parse(&config.origin).map_err(|_| "Invalid IAM verification origin")?;
        if authority.is_empty()
            || authority.contains('@')
            || config.origin.contains('\\')
            || config
                .origin
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || endpoint.path() != "/"
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("IAM verification requires an HTTPS origin");
        }
        endpoint.set_path(PATH);
        let identity = zeroize::Zeroizing::new(read_local_file(&config.identity_file, PEM_LIMIT)?);
        let roots = read_local_file(&config.iam_ca_file, PEM_LIMIT)?;
        let roots = reqwest::Certificate::from_pem_bundle(&roots)
            .map_err(|_| "Invalid IAM verification roots")?;
        if roots.is_empty() {
            return Err("Missing IAM verification roots");
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .tls_built_in_root_certs(false)
            .identity(
                Identity::from_pem(&identity).map_err(|_| "Invalid Hive verification identity")?,
            )
            .timeout(Duration::from_secs(2));
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        let client = builder.build().map_err(|_| "Invalid IAM transport")?;
        Ok(Self { client, endpoint })
    }
}

fn decision(bytes: &[u8], challenge: Uuid) -> Result<bool, VerificationUnavailable> {
    let response: Decision = serde_json::from_slice(bytes).map_err(|_| VerificationUnavailable)?;
    (response.challenge == challenge)
        .then_some(response.verified)
        .ok_or(VerificationUnavailable)
}

#[async_trait]
impl VerifiedAddress for HttpVerifiedAddress {
    async fn owns(
        &self,
        principal: &PrincipalRef,
        address: &str,
    ) -> Result<bool, VerificationUnavailable> {
        let challenge = Uuid::new_v4();
        let mut reply = self
            .client
            .post(self.endpoint.clone())
            .json(&Check {
                challenge,
                issuer: &principal.issuer,
                subject: principal.subject,
                address,
            })
            .send()
            .await
            .map_err(|_| VerificationUnavailable)?;
        if reply.status() != StatusCode::OK {
            return Err(VerificationUnavailable);
        }
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| VerificationUnavailable)? {
            if chunk.len() > MAX_REPLY - body.len() {
                return Err(VerificationUnavailable);
            }
            body.extend_from_slice(&chunk);
        }
        decision(&body, challenge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_correlated_boolean_decision_is_conclusive() {
        let challenge = Uuid::new_v4();
        for verified in [true, false] {
            let reply = serde_json::to_vec(
                &serde_json::json!({ "challenge":challenge, "verified":verified }),
            )
            .unwrap();
            assert_eq!(decision(&reply, challenge).unwrap(), verified);
            assert!(decision(&reply, Uuid::new_v4()).is_err());
        }
        assert!(decision(br#"{"verified":true}"#, challenge).is_err());
    }
}
