use async_trait::async_trait;
use reqwest::{Client, Response};
use serde_json::Value;
use std::time::Duration;
use tracing::{debug, error, info};

use hive_configuration::ExternalProviderServiceConfig;
use hive_domain::port::service::{
    ExternalMember, ExternalOrganizationInfo, ExternalProviderClient,
};
use rustycog::core::error::DomainError;

/// HTTP client implementation for External Provider Service
#[derive(Debug, Clone)]
pub struct HttpExternalProviderClient {
    base_url: String,
    api_key: Option<String>,
    client: Client,
}

impl HttpExternalProviderClient {
    /// Create a new HTTP client for external provider service
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built.
    pub fn new(
        base_url: impl AsRef<str>,
        api_key: Option<String>,
        timeout_seconds: u64,
        _max_retries: u32,
    ) -> Result<Self, DomainError> {
        let parsed = reqwest::Url::parse(base_url.as_ref().trim()).map_err(|_| {
            DomainError::external_service_error(
                "external_provider_service",
                "invalid external provider base URL",
            )
        })?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(DomainError::external_service_error(
                "external_provider_service",
                "external provider base URL must be a plain HTTP(S) origin",
            ));
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .timeout(Duration::from_secs(timeout_seconds))
            .user_agent("Hive/1.0")
            .build()
            .map_err(|e| {
                DomainError::external_service_error("external_provider_service", &e.to_string())
            })?;

        Ok(Self {
            base_url: base_url.as_ref().trim_end_matches('/').to_string(),
            api_key,
            client,
        })
    }

    /// Create a new HTTP client from configuration
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the HTTP client cannot be built from `config`.
    pub fn from_config(config: &ExternalProviderServiceConfig) -> Result<Self, DomainError> {
        Self::new(
            config.base_url.clone(),
            config.api_key.clone(),
            config.timeout_seconds,
            config.max_retries,
        )
    }

    /// Build headers for HTTP requests
    fn build_headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );

        if let Some(ref api_key) = self.api_key {
            if let Ok(auth_value) =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {api_key}"))
            {
                headers.insert(reqwest::header::AUTHORIZATION, auth_value);
            }
        }

        headers
    }

    /// Handle HTTP response and extract JSON
    async fn handle_response<T>(&self, response: Response) -> Result<T, DomainError>
    where
        T: serde::de::DeserializeOwned,
    {
        let status = response.status();
        let response_text = response.text().await.map_err(|e| {
            DomainError::external_service_error("external_provider_service", &e.to_string())
        })?;

        debug!("External provider service response: status={}", status);

        if !status.is_success() {
            error!("External provider service error: status={}", status);
            return Err(DomainError::external_service_error(
                "external_provider_service",
                &format!("HTTP {status}"),
            ));
        }

        serde_json::from_str(&response_text).map_err(|_| {
            error!("Failed to parse external provider JSON response");
            DomainError::external_service_error(
                "external_provider_service",
                "Invalid JSON response",
            )
        })
    }

    /// Make POST request to external provider service
    async fn post<T>(&self, endpoint: &str, body: &Value) -> Result<T, DomainError>
    where
        T: serde::de::DeserializeOwned,
    {
        let url = format!("{}/{}", self.base_url, endpoint.trim_start_matches('/'));
        debug!(endpoint = %endpoint, "Making POST request to external provider service");

        let response = self
            .client
            .post(&url)
            .headers(self.build_headers())
            .json(body)
            .send()
            .await
            .map_err(|_| {
                error!(endpoint = %endpoint, "Failed to make POST request to external provider");
                DomainError::external_service_error(
                    "external_provider_service",
                    "External provider request failed",
                )
            })?;

        self.handle_response(response).await
    }
}

#[async_trait]
impl ExternalProviderClient for HttpExternalProviderClient {
    async fn validate_config(
        &self,
        provider_source: &str,
        config: &Value,
    ) -> Result<(), DomainError> {
        info!("Validating config for provider: {:?}", provider_source);

        let request_body = serde_json::json!({
            "provider_source": provider_source,
            "config": config
        });

        let _: Value = self.post("/config/validate", &request_body).await?;
        Ok(())
    }

    async fn test_connection(
        &self,
        provider_source: &str,
        config: &Value,
    ) -> Result<bool, DomainError> {
        info!("Testing connection for provider: {:?}", provider_source);

        let request_body = serde_json::json!({
            "provider_source": provider_source,
            "config": config
        });

        let response: Value = self.post("/connection/test", &request_body).await?;

        response
            .get("connected")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| {
                DomainError::external_service_error(
                    "external_provider_service",
                    "Invalid response format for connection test",
                )
            })
    }

    async fn sync_members(
        &self,
        provider_source: &str,
        config: &Value,
    ) -> Result<Vec<ExternalMember>, DomainError> {
        info!("Syncing members for provider: {:?}", provider_source);
        self.get_members(provider_source, config).await
    }

    async fn get_organization_info(
        &self,
        provider_source: &str,
        config: &Value,
    ) -> Result<ExternalOrganizationInfo, DomainError> {
        info!(
            "Getting organization info for provider: {:?}",
            provider_source
        );

        let request_body = serde_json::json!({
            "provider_source": provider_source,
            "config": config
        });

        self.post("/organization/info", &request_body).await
    }

    async fn get_members(
        &self,
        provider_source: &str,
        config: &Value,
    ) -> Result<Vec<ExternalMember>, DomainError> {
        info!("Getting members for provider: {:?}", provider_source);

        let request_body = serde_json::json!({
            "provider_source": provider_source,
            "config": config
        });

        let response: Value = self.post("/members", &request_body).await?;

        response
            .get("members")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                DomainError::external_service_error(
                    "external_provider_service",
                    "Invalid response format for members list",
                )
            })?
            .iter()
            .map(|member_value| {
                serde_json::from_value(member_value.clone()).map_err(|e| {
                    error!("Failed to deserialize member: {}", e);
                    DomainError::external_service_error(
                        "external_provider_service",
                        &format!("Invalid member format: {e}"),
                    )
                })
            })
            .collect()
    }

    async fn is_member(
        &self,
        provider_source: &str,
        config: &Value,
        username: &str,
    ) -> Result<bool, DomainError> {
        info!(
            "Checking membership for user '{}' with provider: {:?}",
            username, provider_source
        );

        let request_body = serde_json::json!({
            "provider_source": provider_source,
            "config": config,
            "username": username
        });

        let response: Value = self.post("/members/check", &request_body).await?;

        response
            .get("is_member")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| {
                DomainError::external_service_error(
                    "external_provider_service",
                    "Invalid response format for membership check",
                )
            })
    }
}

#[cfg(test)]
mod client_hardening_tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn rejects_non_origin_urls_and_accepts_plain_http_or_https() {
        for bad in [
            "not-a-url",
            "ftp://provider.example",
            "https://user:pass@provider.example",
            "https://provider.example?leak=1",
            "https://provider.example#frag",
        ] {
            assert!(
                HttpExternalProviderClient::new(bad, None, 5, 0).is_err(),
                "expected rejection for {bad}"
            );
        }
        let cfg = ExternalProviderServiceConfig {
            base_url: "https://provider.example/".into(),
            api_key: Some("secret-token".into()),
            timeout_seconds: 5,
            max_retries: 0,
        };
        let client = HttpExternalProviderClient::from_config(&cfg).expect("valid config");
        assert_eq!(client.base_url, "https://provider.example");
    }

    #[tokio::test]
    async fn disables_redirects_and_redacts_upstream_error_bodies() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/connection/test"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"connected": true})),
            )
            .mount(&server)
            .await;
        let client =
            HttpExternalProviderClient::new(server.uri(), Some("k".into()), 5, 0).expect("client");
        assert!(client
            .test_connection("github", &serde_json::json!({}))
            .await
            .expect("connected"));

        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/config/validate"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "http://169.254.169.254/latest/meta-data"),
            )
            .mount(&server)
            .await;
        let redirect_err = client
            .validate_config("github", &serde_json::json!({}))
            .await
            .expect_err("redirect must not be followed");
        assert!(redirect_err.to_string().contains("302"));

        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/config/validate"))
            .respond_with(ResponseTemplate::new(500).set_body_string("SUPER_SECRET_TOKEN_12345"))
            .mount(&server)
            .await;
        let err = client
            .validate_config("github", &serde_json::json!({}))
            .await
            .expect_err("500 error");
        let msg = err.to_string();
        assert!(msg.contains("500"));
        assert!(!msg.contains("SUPER_SECRET_TOKEN_12345"));

        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/config/validate"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not-json"))
            .mount(&server)
            .await;
        let json_err = client
            .validate_config("github", &serde_json::json!({}))
            .await
            .expect_err("invalid json");
        assert!(json_err.to_string().contains("Invalid JSON"));
    }
}
