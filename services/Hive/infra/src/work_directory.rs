//! Private mTLS control-plane transport. A service error never means an absent block.
use crate::iam::directory_enrollment::{read_local_file, read_token};
use async_trait::async_trait;
use hive_configuration::AppConfig;
use hive_domain::port::{
    directory::{DirectoryClient, Reply, Request},
    repository::directory_enrollment::EnrollmentError,
};
use reqwest::{header::HeaderValue, redirect::Policy, Client, Identity, StatusCode, Url};
use std::time::Duration;

const MAX_BODY: usize = 6 * 1024 * 1024;
const INVALID: &str = "Invalid private directory configuration";

/// One verified service origin, with fresh requests for every protected use.
pub struct HttpDirectory {
    client: Client,
    endpoint: Url,
    token: HeaderValue,
}

impl HttpDirectory {
    /// # Errors
    /// Rejects missing or reused workload credentials, origins or TLS material.
    pub fn from_config(config: &AppConfig) -> Result<Self, &'static str> {
        let settings = &config.directory_enrollment;
        let source = settings.work_connect.as_ref().ok_or(INVALID)?;
        let iam = settings.http.as_ref().ok_or(INVALID)?;
        let mut endpoint = Url::parse(&source.origin).map_err(|_| INVALID)?;
        if endpoint.scheme() != "https"
            || !endpoint.has_host()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || source.identity_file == iam.identity_file
        {
            return Err(INVALID);
        }
        endpoint.set_path("/work-connect/internal/directory/v1/control");
        let token = read_token(&source.token_file, &config.iam_service.api_key)?;
        for path in [iam.token_file.as_deref(), iam.link_token_file.as_deref()]
            .into_iter()
            .flatten()
        {
            if token == read_token(path, &config.iam_service.api_key)? {
                return Err(INVALID);
            }
        }
        let identity = Identity::from_pem(&read_local_file(&source.identity_file, 65536)?)
            .map_err(|_| INVALID)?;
        let ca = reqwest::Certificate::from_pem_bundle(&read_local_file(&source.ca_file, 65536)?)
            .map_err(|_| INVALID)?;
        if ca.is_empty() {
            return Err(INVALID);
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .tls_built_in_root_certs(false)
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .identity(identity);
        for cert in ca {
            builder = builder.add_root_certificate(cert);
        }
        Ok(Self {
            client: builder.build().map_err(|_| INVALID)?,
            endpoint,
            token,
        })
    }
}

#[async_trait]
impl DirectoryClient for HttpDirectory {
    async fn execute(&self, request: &Request) -> Result<Reply, EnrollmentError> {
        let pull = matches!(request.action, hive_domain::port::directory::Action::Pull);
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .header("x-work-directory-control", self.token.clone())
            .timeout(Duration::from_secs(if pull { 40 } else { 6 }))
            .json(request)
            .send()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::CONFLICT => return Err(EnrollmentError::Conflict),
            StatusCode::FORBIDDEN => return Err(EnrollmentError::Denied),
            _ => return Err(EnrollmentError::Unavailable),
        }
        let mut body = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?
        {
            if part.len() > MAX_BODY - body.len() {
                return Err(EnrollmentError::Unavailable);
            }
            body.extend_from_slice(&part);
        }
        serde_json::from_slice(&body).map_err(|_| EnrollmentError::Unavailable)
    }
}
