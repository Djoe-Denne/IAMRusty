//! HTTP client for Manifesto binding grant snapshots.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use lazaret_configuration::ManifestoServiceConfig;
use lazaret_domain::{BindingGrantSnapshot, BindingGrantSnapshotPort, GrantFetchError};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::Client;
use serde::Serialize;
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_GRANT_SNAPSHOT_BYTES: usize = 256 * 1024;

fn validate_manifesto_base_url(base_url: &str, hardened: bool) -> Result<bool, GrantFetchError> {
    let parsed = reqwest::Url::parse(base_url.trim())
        .map_err(|_| GrantFetchError::Transport("invalid Manifesto base URL".to_owned()))?;
    if !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(GrantFetchError::Transport(
            "Manifesto base URL must not contain credentials, query, or fragment".to_owned(),
        ));
    }
    match parsed.scheme() {
        "https" => Ok(true),
        "http" if !hardened => Ok(false),
        _ => Err(GrantFetchError::Transport(
            "Manifesto base URL must use https:// in hardened runtimes".to_owned(),
        )),
    }
}

/// HTTP adapter for [`BindingGrantSnapshotPort`].
#[derive(Clone)]
pub struct HttpBindingGrantClient {
    base_url: String,
    bearer_token: Zeroizing<String>,
    hs256_secret: Option<Zeroizing<String>>,
    issuer: String,
    audience: String,
    client: Client,
}

impl fmt::Debug for HttpBindingGrantClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpBindingGrantClient")
            .field("base_url", &self.base_url)
            .field(
                "bearer_token",
                &if self.bearer_token.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field(
                "hs256_secret",
                &self.hs256_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("issuer", &self.issuer)
            .field("audience", &self.audience)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize)]
struct GrantSnapshotClaims {
    sub: String,
    iss: String,
    aud: String,
    exp: i64,
    iat: i64,
    jti: String,
}

impl HttpBindingGrantClient {
    /// Build a client. Empty `bearer_token` omits the Authorization header when
    /// no HS256 secret is configured.
    ///
    /// # Errors
    ///
    /// Returns [`GrantFetchError::Transport`] if the base URL is rejected or the HTTP client cannot be built.
    pub fn new(
        base_url: impl AsRef<str>,
        timeout_seconds: u64,
        bearer_token: impl Into<String>,
    ) -> Result<Self, GrantFetchError> {
        let base_url_str = base_url.as_ref().trim();
        let https_only = validate_manifesto_base_url(
            base_url_str,
            security_invariants::is_hardened_process_env(),
        )?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .https_only(https_only)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(timeout_seconds))
            .user_agent("Lazaret/1.0")
            .build()
            .map_err(|error| GrantFetchError::Transport(error.to_string()))?;
        Ok(Self {
            base_url: base_url_str.trim_end_matches('/').to_owned(),
            bearer_token: Zeroizing::new(bearer_token.into()),
            hs256_secret: None,
            issuer: "aiforall-platform".to_owned(),
            audience: "manifesto-bindings".to_owned(),
            client,
        })
    }

    /// Build from typed config. Non-empty `bearer_token` is sent as-is; otherwise a
    /// platform HS256 JWT is signed when `hs256_secret` is present.
    ///
    /// # Errors
    ///
    /// Returns [`GrantFetchError::Transport`] if the base URL is rejected or the HTTP client cannot be built.
    pub fn from_config(config: &ManifestoServiceConfig) -> Result<Self, GrantFetchError> {
        let mut client = Self::new(
            &config.base_url,
            config.timeout_seconds,
            config.bearer_token.clone(),
        )?;
        client.hs256_secret = config
            .hs256_secret
            .as_ref()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(Zeroizing::new);
        client.issuer = if config.issuer.trim().is_empty() {
            "aiforall-platform".to_owned()
        } else {
            config.issuer.clone()
        };
        client.audience = if config.audience.trim().is_empty() {
            "manifesto-bindings".to_owned()
        } else {
            config.audience.clone()
        };
        Ok(client)
    }

    fn build_headers(&self) -> Result<HeaderMap, GrantFetchError> {
        let mut headers = HeaderMap::new();
        let Some(token) = self.authorization_token()? else {
            return Ok(headers);
        };
        let mut value = HeaderValue::from_str(&format!("Bearer {}", token.as_str()))
            .map_err(|error| GrantFetchError::Transport(error.to_string()))?;
        value.set_sensitive(true);
        headers.insert(AUTHORIZATION, value);
        Ok(headers)
    }

    fn authorization_token(&self) -> Result<Option<Zeroizing<String>>, GrantFetchError> {
        if !self.bearer_token.is_empty() {
            return Ok(Some(self.bearer_token.clone()));
        }
        let Some(secret) = self.hs256_secret.as_deref() else {
            return Ok(None);
        };
        Ok(Some(Zeroizing::new(sign_grant_snapshot_jwt(
            secret.as_str(),
            &self.issuer,
            &self.audience,
        )?)))
    }
}

fn sign_grant_snapshot_jwt(
    secret: &str,
    issuer: &str,
    audience: &str,
) -> Result<String, GrantFetchError> {
    let now = chrono::Utc::now();
    let claims = GrantSnapshotClaims {
        sub: Uuid::new_v4().to_string(),
        iss: issuer.to_owned(),
        aud: audience.to_owned(),
        exp: (now + chrono::Duration::hours(1)).timestamp(),
        iat: now.timestamp(),
        jti: Uuid::new_v4().to_string(),
    };
    let encoding_key = EncodingKey::from_secret(secret.as_bytes())
        .map_err(|error| GrantFetchError::Transport(error.to_string()))?;
    encode(&Header::new(Algorithm::HS256), &claims, &encoding_key)
        .map_err(|error| GrantFetchError::Transport(error.to_string()))
}

#[async_trait]
impl BindingGrantSnapshotPort for HttpBindingGrantClient {
    async fn fetch(
        &self,
        project_id: Uuid,
        component_id: Uuid,
        principal: Option<Uuid>,
    ) -> Result<BindingGrantSnapshot, GrantFetchError> {
        let mut url = format!(
            "{}/api/projects/{project_id}/bindings/{component_id}",
            self.base_url
        );
        if let Some(principal) = principal {
            url.push_str("?principal=");
            url.push_str(&principal.to_string());
        }
        let headers = self.build_headers()?;
        let mut response = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|error| GrantFetchError::Transport(error.to_string()))?;
        let status = response.status();
        if status.as_u16() == 404 {
            return Err(GrantFetchError::NotFound);
        }
        if !status.is_success() {
            return Err(GrantFetchError::Transport(format!(
                "unexpected status {status}"
            )));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_GRANT_SNAPSHOT_BYTES as u64)
        {
            return Err(GrantFetchError::Transport(
                "binding grant snapshot exceeds size limit".to_owned(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| GrantFetchError::Transport(error.to_string()))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_GRANT_SNAPSHOT_BYTES {
                return Err(GrantFetchError::Transport(
                    "binding grant snapshot exceeds size limit".to_owned(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| GrantFetchError::Transport(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{validate_manifesto_base_url, HttpBindingGrantClient};
    use lazaret_configuration::ManifestoServiceConfig;
    use lazaret_domain::BindingGrantSnapshotPort;
    use uuid::Uuid;

    #[test]
    fn debug_redacts_bearer_token_and_hs256_secret() {
        let secret_bearer = "bearer-super-secret-value-1234";
        let secret_hs256 = "hs256-super-secret-value-567890123456";
        let cfg = ManifestoServiceConfig {
            base_url: "https://manifesto.internal:8443/manifesto".to_owned(),
            timeout_seconds: 5,
            bearer_token: secret_bearer.to_owned(),
            hs256_secret: Some(secret_hs256.to_owned()),
            issuer: "aiforall-platform".to_owned(),
            audience: "manifesto-bindings".to_owned(),
        };
        let client = HttpBindingGrantClient::from_config(&cfg).expect("client");
        let rendered = format!("{client:?}");
        assert!(!rendered.contains(secret_bearer), "{rendered}");
        assert!(!rendered.contains(secret_hs256), "{rendered}");
        assert!(rendered.contains("[REDACTED]"), "{rendered}");
    }

    #[test]
    fn base_url_enforces_https_in_hardened_mode_and_forbids_userinfo() {
        assert!(validate_manifesto_base_url("https://manifesto.internal:8443", true).unwrap());
        assert!(validate_manifesto_base_url("http://127.0.0.1:8080/manifesto", true).is_err());
        assert!(!validate_manifesto_base_url("http://127.0.0.1:8080/manifesto", false).unwrap());
        assert!(
            validate_manifesto_base_url("https://user:pass@manifesto.internal:8443", false)
                .is_err()
        );
    }

    #[tokio::test]
    async fn fetch_rejects_responses_exceeding_256kib_cap() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b' '; 300 * 1024]))
            .mount(&server)
            .await;
        let client = HttpBindingGrantClient::new(server.uri(), 5, "").expect("client");
        let err = client
            .fetch(Uuid::new_v4(), Uuid::new_v4(), None)
            .await
            .expect_err("oversized snapshot must be rejected");
        assert!(err.to_string().contains("size limit"), "{err}");
    }
}
