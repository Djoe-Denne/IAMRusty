//! Separate, one-shot HTTPS transport for an already reserved Hive close.

use async_trait::async_trait;
use hive_configuration::AppConfig;
use hive_domain::port::{
    directory::{LinkEvidence, LinkLookup},
    repository::directory_enrollment::{EnrollmentError, IamFenceAcknowledgement},
    service::directory_enrollment::IamEnrollmentFence,
};
use reqwest::{header::HeaderValue, redirect::Policy, Client, Identity, StatusCode, Url};
use std::{fs, io::Read, time::Duration};

const TOKEN_HEADER: &str = "x-iam-directory-enrollment-token";
const LINK_HEADER: &str = "x-iam-directory-link-token";
const LINK_PATH: &str = "/iam/internal/directory-enrollment/v1/confirmed-link";
const CLOSE_PATH: &str = "/iam/internal/directory-enrollment/v1/close-s01";
const MAX_BODY: usize = 512;
const MAX_PEM_BYTES: u64 = 64 * 1024;
const MAX_TOKEN_FILE_BYTES: u64 = 258;

pub struct HttpIamEnrollmentFence {
    client: Client,
    url: Url,
    token: Option<HeaderValue>,
    link: Option<HeaderValue>,
}

impl HttpIamEnrollmentFence {
    /// # Errors
    /// Requires a dedicated credential, local client identity and pinned IAM trust roots.
    pub fn from_config(config: &AppConfig) -> Result<Self, &'static str> {
        let http = config
            .directory_enrollment
            .http
            .as_ref()
            .filter(|_| config.directory_enrollment.enabled)
            .ok_or("Missing directory enrollment HTTP configuration")?;
        let mut url = Url::parse(&http.origin).map_err(|_| "Invalid IAM enrollment origin")?;
        if url.scheme() != "https"
            || url.host().is_none()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(1..=15).contains(&http.timeout_seconds)
        {
            return Err("Invalid IAM enrollment HTTPS origin or deadline");
        }
        url.set_path(CLOSE_PATH);
        let identity = read_local_file(&http.identity_file, MAX_PEM_BYTES)?;
        let identity =
            Identity::from_pem(&identity).map_err(|_| "Invalid Hive enrollment identity")?;
        let ca = read_local_file(&http.iam_ca_file, MAX_PEM_BYTES)?;
        let roots = reqwest::Certificate::from_pem_bundle(&ca)
            .map_err(|_| "Invalid IAM enrollment trust roots")?;
        if roots.is_empty() {
            return Err("Empty IAM enrollment trust roots");
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .tls_built_in_root_certs(false)
            .identity(identity)
            .timeout(Duration::from_secs(http.timeout_seconds));
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        let client = builder
            .build()
            .map_err(|_| "Invalid IAM enrollment transport")?;
        let token = http
            .token_file
            .as_deref()
            .map(|path| read_token(path, &config.iam_service.api_key))
            .transpose()?;
        let link = http
            .link_token_file
            .as_deref()
            .map(|path| read_token(path, &config.iam_service.api_key))
            .transpose()?;
        if token.is_some() && link == token {
            return Err("Missing or reused link evidence credential");
        }
        Ok(Self {
            client,
            url,
            token,
            link,
        })
    }
}

pub(crate) fn read_token(path: &str, old: &str) -> Result<HeaderValue, &'static str> {
    let raw = String::from_utf8(read_local_file(path, MAX_TOKEN_FILE_BYTES)?)
        .map_err(|_| "Invalid directory enrollment credential")?;
    let token = raw.trim_end_matches(['\r', '\n']);
    if !(32..=256).contains(&token.len())
        || !token.bytes().all(|b| b.is_ascii_graphic())
        || token == old.trim()
    {
        return Err("Invalid or reused directory enrollment credential");
    }
    let mut header =
        HeaderValue::from_str(token).map_err(|_| "Invalid directory enrollment credential")?;
    header.set_sensitive(true);
    Ok(header)
}

pub(crate) fn read_local_file(path: &str, limit: u64) -> Result<Vec<u8>, &'static str> {
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Err("Directory enrollment configuration must be a regular file");
    }
    let mut bytes = Vec::new();
    let file =
        fs::File::open(path).map_err(|_| "Directory enrollment configuration unavailable")?;
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Directory enrollment configuration unavailable")?;
    if bytes.len() as u64 > limit {
        return Err("Directory enrollment configuration exceeds its byte limit");
    }
    Ok(bytes)
}

#[async_trait]
impl IamEnrollmentFence for HttpIamEnrollmentFence {
    async fn confirmed_link(
        &self,
        lookup: LinkLookup,
    ) -> Result<Option<LinkEvidence>, EnrollmentError> {
        let mut url = self.url.clone();
        url.set_path(LINK_PATH);
        let mut req = self.client.post(url);
        if let Some(credential) = &self.link {
            req = req.header(LINK_HEADER, credential.clone());
        }
        let mut response = req
            .json(&lookup)
            .send()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?;
        if response.status() != StatusCode::OK {
            return Err(EnrollmentError::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?
        {
            if chunk.len() > MAX_BODY - bytes.len() {
                return Err(EnrollmentError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| EnrollmentError::Unavailable)
    }

    async fn close_s01(
        &self,
        intent: IamFenceAcknowledgement,
    ) -> Result<IamFenceAcknowledgement, EnrollmentError> {
        let body = serde_json::to_vec(&intent).map_err(|_| EnrollmentError::Unavailable)?;
        if body.len() > MAX_BODY {
            return Err(EnrollmentError::Unavailable);
        }
        let mut req = self
            .client
            .post(self.url.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if let Some(token) = &self.token {
            req = req.header(TOKEN_HEADER, token.clone());
        }
        let mut reply = req
            .body(body)
            .send()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?;
        match reply.status() {
            StatusCode::OK => (),
            StatusCode::CONFLICT => return Err(EnrollmentError::Conflict),
            // Workload refusal is not an end-user authorization decision.
            _ => return Err(EnrollmentError::Unavailable),
        }
        if reply
            .content_length()
            .is_some_and(|len| len > MAX_BODY as u64)
        {
            return Err(EnrollmentError::Unavailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = reply
            .chunk()
            .await
            .map_err(|_| EnrollmentError::Unavailable)?
        {
            if chunk.len() > MAX_BODY - bytes.len() {
                return Err(EnrollmentError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| EnrollmentError::Unavailable)
    }
}
