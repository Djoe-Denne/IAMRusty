//! One-shot private Hive → IAM requests, using only the service's own identity.
use async_trait::async_trait;
use hive_configuration::AppConfig;
use hive_domain::port::{
    service::WorkloadIdentity,
    work_connection::{IamWorkConnectionClient, WorkError, WorkReply, WorkRequest},
};
use reqwest::{redirect::Policy, Client, Identity, StatusCode, Url};
use rustycog::permission::PrincipalRef;
use std::{fs, sync::Arc, time::Duration};
use uuid::Uuid;

const CREDENTIAL: &str = "iam-internal-token";
const MAX_REPLY: usize = 1024 * 1024;

pub struct HttpWorkConnectionClient {
    client: Client,
    origin: Url,
    workload: Arc<dyn WorkloadIdentity>,
}

impl HttpWorkConnectionClient {
    /// # Errors
    /// Requires a dedicated HTTPS origin, a local TLS identity and workload credential.
    pub fn from_config(config: &AppConfig) -> Result<Self, &'static str> {
        let iam = &config.iam_service;
        let origin = Url::parse(&iam.base_url).map_err(|_| "Invalid IAM administration origin")?;
        if origin.scheme() != "https"
            || origin.path() != "/"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || iam.timeout_seconds == 0
            || !config.server.tls_enabled
        {
            return Err("Work administration requires verified HTTPS");
        }
        let server = &config.server;
        let mut pem = fs::read(&server.tls_cert_path).map_err(|_| "Missing Hive certificate")?;
        pem.push(b'\n');
        pem.extend(fs::read(&server.tls_key_path).map_err(|_| "Missing Hive private key")?);
        let identity = Identity::from_pem(&pem).map_err(|_| "Invalid Hive TLS identity")?;
        let ca = fs::read(&server.tls_client_ca_path).map_err(|_| "Missing mesh trust roots")?;
        let roots =
            reqwest::Certificate::from_pem_bundle(&ca).map_err(|_| "Invalid mesh trust roots")?;
        if roots.is_empty() {
            return Err("Empty mesh trust roots");
        }
        let mut builder = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .tls_built_in_root_certs(false)
            .identity(identity)
            .timeout(Duration::from_secs(iam.timeout_seconds));
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        let client = builder
            .build()
            .map_err(|_| "Invalid IAM administration transport")?;
        let workload =
            super::compose_workload_identity(iam.workload.as_ref(), &iam.api_key, CREDENTIAL)
                .map_err(|_| "Invalid Hive workload credential")?;
        Ok(Self {
            client,
            origin,
            workload,
        })
    }
}

#[async_trait]
impl IamWorkConnectionClient for HttpWorkConnectionClient {
    async fn dispatch(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        correlation_id: Uuid,
        request: &WorkRequest,
    ) -> Result<WorkReply, WorkError> {
        let credential = self
            .workload
            .resolve(CREDENTIAL)
            .await
            .map_err(|_| WorkError::Unavailable)?;
        let mut url = self.origin.clone();
        url.set_path(&format!(
            "/iam/internal/organizations/{organization}/work-connections/v1"
        ));
        let mut credential_header = reqwest::header::HeaderValue::from_str(&credential.secret)
            .map_err(|_| WorkError::Unavailable)?;
        credential_header.set_sensitive(true);
        let mut response = self
            .client
            .post(url)
            .header("x-iam-internal-token", credential_header)
            .json(&serde_json::json!({
                "actor":{"issuer":actor.issuer,"subject":actor.subject},
                "correlation_id":correlation_id,"request":request,
            }))
            .send()
            .await
            .map_err(|_| WorkError::Unavailable)?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::BAD_REQUEST => return Err(WorkError::Invalid),
            StatusCode::NOT_FOUND => return Err(WorkError::NotFound),
            StatusCode::CONFLICT => return Err(WorkError::Conflict),
            // A workload rejection is not an end-user permission decision.
            _ => return Err(WorkError::Unavailable),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| WorkError::Unavailable)? {
            if chunk.len() > MAX_REPLY - bytes.len() {
                return Err(WorkError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| WorkError::Unavailable)
    }
}
