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

    #[test]
    fn from_config_rejects_untrusted_origins_and_invalid_tls_material() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.pem");
        let invalid = dir.path().join("invalid.pem");
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&invalid, b"not-a-pem").unwrap();

        for bad_origin in [
            "http://iam.example.test",
            "https://user@iam.example.test/",
            "https://iam.example.test/extra",
            "https://iam.example.test/?q=1",
            "https://iam.example.test/#frag",
            "https://iam.example.test\n",
            "not-a-url",
        ] {
            let cfg = VerifiedAddressConfig {
                origin: bad_origin.to_string(),
                identity_file: invalid.to_string_lossy().into_owned(),
                iam_ca_file: invalid.to_string_lossy().into_owned(),
            };
            assert!(HttpVerifiedAddress::from_config(&cfg).is_err());
        }

        let missing = dir.path().join("missing.pem");
        for (id_path, ca_path) in [
            (&missing, &invalid),
            (&invalid, &missing),
            (&invalid, &empty),
            (&invalid, &invalid),
        ] {
            let cfg = VerifiedAddressConfig {
                origin: "https://iam.example.test".to_string(),
                identity_file: id_path.to_string_lossy().into_owned(),
                iam_ca_file: ca_path.to_string_lossy().into_owned(),
            };
            assert!(HttpVerifiedAddress::from_config(&cfg).is_err());
        }
    }

    #[tokio::test]
    async fn from_config_builds_mtls_client_and_owns_fails_closed_on_transport_error() {
        let dir = tempfile::tempdir().unwrap();
        let ca_cert = rcgen::generate_simple_self_signed(vec!["iam.example.test".into()]).unwrap();
        let client_cert = rcgen::generate_simple_self_signed(vec!["hive-address".into()]).unwrap();
        let ca_path = dir.path().join("ca.pem");
        let id_path = dir.path().join("identity.pem");
        let bad_id_path = dir.path().join("bad-identity.pem");
        std::fs::write(&ca_path, ca_cert.cert.pem()).unwrap();
        std::fs::write(
            &id_path,
            format!(
                "{}\n{}",
                client_cert.cert.pem(),
                client_cert.key_pair.serialize_pem()
            ),
        )
        .unwrap();
        std::fs::write(&bad_id_path, b"not-a-valid-identity").unwrap();

        let bad_cfg = VerifiedAddressConfig {
            origin: "https://127.0.0.1:443".to_string(),
            identity_file: bad_id_path.to_string_lossy().into_owned(),
            iam_ca_file: ca_path.to_string_lossy().into_owned(),
        };
        assert!(HttpVerifiedAddress::from_config(&bad_cfg).is_err());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let cfg = VerifiedAddressConfig {
            origin: format!("https://127.0.0.1:{port}"),
            identity_file: id_path.to_string_lossy().into_owned(),
            iam_ca_file: ca_path.to_string_lossy().into_owned(),
        };
        let client = HttpVerifiedAddress::from_config(&cfg).unwrap();
        let principal = PrincipalRef::new("https://iam.example.test", Uuid::new_v4()).unwrap();
        assert!(client.owns(&principal, "user@example.test").await.is_err());
    }
}
