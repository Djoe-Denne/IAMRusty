//! Server invoke bound to the current binding (P0 DTOs, live Manifesto grants).

use std::sync::Arc;
use std::time::Duration;

use apparatus_contracts::{
    Capability, InvokeRequest, InvokeResponse, INVOKE_PATH, MAX_PAYLOAD_BYTES,
};
use async_trait::async_trait;
use lazaret_domain::{
    AsyncKvStore, CallOrigin, ConnectorError, ConnectorProxy, GrantAuthorizationRequest,
    GrantDecision, GrantDenyReason, GrantFetchError, IdentityError, SecretError, SecretResolver,
};
use thiserror::Error;
use uuid::Uuid;

use crate::{GrantService, IdentityService};

/// Resolves an isolated plugin HTTP base URL by binding (and instance).
///
/// `None` keeps in-process dispatch (T7). Implementations must not call kube.
#[async_trait]
pub trait PluginEndpointLocator: Send + Sync {
    /// Runtime resolution is always binding/version-bound and fallible. The
    /// legacy `Option`/digest methods below are never a fallback for this path.
    async fn locate_runtime(
        &self,
        snapshot: &apparatus_contracts::runtime::RuntimeBindingSnapshotV1,
        target: &apparatus_contracts::runtime::RuntimeTargetV1,
    ) -> Result<String, lazaret_domain::runtime::RuntimeError> {
        crate::runtime::runtime_endpoint(snapshot, target)
    }

    /// Return `http://host:port` for this binding, or `None` to stay in-process.
    async fn locate(&self, binding_id: &str, instance_id: &str) -> Option<String>;

    /// Kind/gold hop: same as [`Self::locate`] unless the impl uses `release`
    /// (digest descripteur 0002) to build `plugin-{32hex}.apparatus-plugins.svc`.
    async fn locate_release(
        &self,
        binding_id: &str,
        instance_id: &str,
        release: &str,
    ) -> Option<String> {
        let _ = release;
        self.locate(binding_id, instance_id).await
    }
}

/// Default locator: no hop.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyPluginLocator;

#[async_trait]
impl PluginEndpointLocator for EmptyPluginLocator {
    async fn locate(&self, _binding_id: &str, _instance_id: &str) -> Option<String> {
        None
    }
}

/// Test/config locator: one injected URL for every binding.
#[derive(Debug, Clone)]
pub struct StaticPluginLocator {
    url: String,
}

impl StaticPluginLocator {
    /// Wire a plugin base URL (`http://127.0.0.1:port` from the test).
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

#[async_trait]
impl PluginEndpointLocator for StaticPluginLocator {
    async fn locate(&self, _binding_id: &str, _instance_id: &str) -> Option<String> {
        if self.url.trim().is_empty() {
            None
        } else {
            Some(self.url.clone())
        }
    }
}

/// Kind/gold locator: DNS formula, no kube client (ADR-0605).
#[derive(Debug, Default, Clone, Copy)]
pub struct DigestDnsPluginLocator;

/// Digest-based routing in one namespace validated as a DNS-1123 label.
#[derive(Debug, Clone)]
pub struct NamespacedDigestDnsPluginLocator {
    namespace: String,
}

/// Invalid namespace supplied to digest DNS routing.
#[derive(Debug, Error)]
#[error("plugin namespace must be a nonempty DNS-1123 label of at most 63 bytes")]
pub struct InvalidPluginNamespace;

impl NamespacedDigestDnsPluginLocator {
    /// Construct a locator without trimming or silently replacing explicit input.
    ///
    /// # Errors
    /// Returns [`InvalidPluginNamespace`] unless the namespace is a DNS-1123 label.
    pub fn try_new(namespace: impl Into<String>) -> Result<Self, InvalidPluginNamespace> {
        let namespace = namespace.into();
        let bytes = namespace.as_bytes();
        let alnum = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        if !(bytes.len() <= 63
            && bytes.first().is_some_and(alnum)
            && bytes.last().is_some_and(alnum)
            && bytes.iter().all(|b| alnum(b) || *b == b'-'))
        {
            return Err(InvalidPluginNamespace);
        }
        Ok(Self { namespace })
    }
}

#[async_trait]
impl PluginEndpointLocator for NamespacedDigestDnsPluginLocator {
    async fn locate(&self, _binding_id: &str, _instance_id: &str) -> Option<String> {
        None
    }

    async fn locate_release(
        &self,
        _binding_id: &str,
        _instance_id: &str,
        release: &str,
    ) -> Option<String> {
        plugin_dns_endpoint_in_namespace(release, &self.namespace)
    }
}

/// `http://plugin-{32 hex}.apparatus-plugins.svc:8080` — same 32 hex as `pod_name_for`.
#[must_use]
pub fn plugin_dns_endpoint(release: &str) -> Option<String> {
    plugin_dns_endpoint_in_namespace(release, "apparatus-plugins")
}

fn plugin_dns_endpoint_in_namespace(release: &str, namespace: &str) -> Option<String> {
    let hex = release
        .strip_prefix("sha256:")
        .unwrap_or_else(|| release.trim())
        .trim();
    if hex.len() < 32 {
        return None;
    }
    let take = hex.get(..32)?;
    if !take
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    Some(format!("http://plugin-{take}.{namespace}.svc:8080"))
}

#[async_trait]
impl PluginEndpointLocator for DigestDnsPluginLocator {
    async fn locate(&self, _binding_id: &str, _instance_id: &str) -> Option<String> {
        None
    }

    async fn locate_release(
        &self,
        _binding_id: &str,
        _instance_id: &str,
        release: &str,
    ) -> Option<String> {
        plugin_dns_endpoint(release)
    }
}

/// Errors from [`InvokeService`].
#[derive(Debug, Error)]
pub enum InvokeError {
    /// Preserve the closed runtime taxonomy for old-token/cutover bypass guards.
    #[error("runtime admission guard refused")]
    RuntimeGuard(apparatus_contracts::runtime::RuntimeErrorCodeV1),
    /// Missing/invalid Lazaret session.
    #[error("unauthorized")]
    Unauthorized,
    /// Grant intersection denied.
    #[error("forbidden: {0}")]
    Forbidden(GrantDenyReason),
    /// Malformed request.
    #[error("bad request: {0}")]
    BadRequest(String),
    /// Manifesto consult failed.
    #[error("grant consult failed")]
    ConsultFailed,
    /// Payload exceeded the platform bound.
    #[error("payload too large")]
    PayloadTooLarge,
    /// Platform I/O failed closed.
    #[error("operation failed")]
    Failed,
}

impl From<IdentityError> for InvokeError {
    fn from(_: IdentityError) -> Self {
        Self::Unauthorized
    }
}

impl From<GrantFetchError> for InvokeError {
    fn from(value: GrantFetchError) -> Self {
        match value {
            GrantFetchError::NotFound => Self::Forbidden(GrantDenyReason::ProjectMismatch),
            GrantFetchError::Transport(_) => Self::ConsultFailed,
        }
    }
}

impl From<ConnectorError> for InvokeError {
    fn from(value: ConnectorError) -> Self {
        match value {
            ConnectorError::Rejected | ConnectorError::Unknown => {
                Self::BadRequest("connector rejected".to_owned())
            }
            ConnectorError::PayloadTooLarge => Self::PayloadTooLarge,
            ConnectorError::FetchFailed => Self::Failed,
        }
    }
}

impl From<SecretError> for InvokeError {
    fn from(value: SecretError) -> Self {
        match value {
            SecretError::InvalidReference => {
                Self::BadRequest("invalid secret reference".to_owned())
            }
            SecretError::ResolveFailed => Self::Failed,
        }
    }
}

/// HTTP invoke application service.
pub struct InvokeService {
    identity: Arc<IdentityService>,
    grants: Arc<GrantService>,
    kv: Arc<dyn AsyncKvStore>,
    secrets: Arc<dyn SecretResolver>,
    connectors: Arc<dyn ConnectorProxy>,
    locator: Arc<dyn PluginEndpointLocator>,
    http: reqwest::Client,
    legacy_admission: Option<Arc<dyn lazaret_domain::runtime::RuntimeAdmissionGuard>>,
}

impl InvokeService {
    /// Wire collaborators with an empty locator (in-process dispatch).
    #[must_use]
    pub fn new(
        identity: Arc<IdentityService>,
        grants: Arc<GrantService>,
        kv: Arc<dyn AsyncKvStore>,
        secrets: Arc<dyn SecretResolver>,
        connectors: Arc<dyn ConnectorProxy>,
    ) -> Self {
        Self::new_with_locator(
            identity,
            grants,
            kv,
            secrets,
            connectors,
            Arc::new(EmptyPluginLocator),
        )
    }

    /// Wire collaborators once, failing closed if the outbound HTTP client cannot be built.
    ///
    /// # Errors
    /// Returns [`InvokeError::Failed`] if the hardened HTTP client cannot be constructed.
    pub fn try_new_with_locator(
        identity: Arc<IdentityService>,
        grants: Arc<GrantService>,
        kv: Arc<dyn AsyncKvStore>,
        secrets: Arc<dyn SecretResolver>,
        connectors: Arc<dyn ConnectorProxy>,
        locator: Arc<dyn PluginEndpointLocator>,
    ) -> Result<Self, InvokeError> {
        let http = build_invoke_http_client()?;
        Ok(Self {
            identity,
            grants,
            kv,
            secrets,
            connectors,
            locator,
            http,
            legacy_admission: None,
        })
    }

    /// Wire collaborators once, including the optional plugin hop locator.
    #[must_use]
    pub fn new_with_locator(
        identity: Arc<IdentityService>,
        grants: Arc<GrantService>,
        kv: Arc<dyn AsyncKvStore>,
        secrets: Arc<dyn SecretResolver>,
        connectors: Arc<dyn ConnectorProxy>,
        locator: Arc<dyn PluginEndpointLocator>,
    ) -> Self {
        let http = build_invoke_http_client().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            identity,
            grants,
            kv,
            secrets,
            connectors,
            locator,
            http,
            legacy_admission: None,
        }
    }

    /// Composition-root-only guard for every legacy invoke, including digest
    /// routing and local dispatch. Runtime effects use their separate admission.
    #[must_use]
    pub fn with_legacy_admission_guard(
        mut self,
        guard: Arc<dyn lazaret_domain::runtime::RuntimeAdmissionGuard>,
    ) -> Self {
        self.legacy_admission = Some(guard);
        self
    }

    /// Verify session, live grant, then dispatch P0 operations.
    ///
    /// HTTP invoke is always [`CallOrigin::Background`]. End-user `principal`
    /// is not accepted on this surface.
    ///
    /// # Errors
    ///
    /// Returns [`InvokeError`] on authz, validation, or platform failure.
    pub async fn invoke(
        &self,
        session_token: &str,
        project_id: Uuid,
        request: InvokeRequest,
    ) -> Result<InvokeResponse, InvokeError> {
        request.validate().map_err(map_contract_error)?;
        let proof = self.identity.verify_session(session_token)?;
        if let Some(guard) = &self.legacy_admission {
            guard
                .require_legacy_identity(&proof.identity)
                .await
                .map_err(InvokeError::RuntimeGuard)?;
        }
        if request.binding_id.as_str() != proof.identity.binding.to_string() {
            return Err(InvokeError::Forbidden(GrantDenyReason::ProjectMismatch));
        }
        let capability = capability_for_operation(&request.operation)?;
        let decision = self
            .grants
            .authorize(&GrantAuthorizationRequest {
                identity: proof.identity.clone(),
                capability: capability.as_str().to_owned(),
                declared: Vec::new(),
                origin: CallOrigin::Background,
                project_id,
            })
            .await?;
        match decision {
            GrantDecision::Allow => {}
            GrantDecision::Deny { reason } => return Err(InvokeError::Forbidden(reason)),
        }
        let instance = proof.identity.instance.to_string();
        if let Some(endpoint) = self
            .locator
            .locate_release(
                request.binding_id.as_str(),
                &instance,
                proof.identity.release.as_str(),
            )
            .await
        {
            return self.forward_invoke(&endpoint, request).await;
        }
        let result = self.dispatch(&request).await?;
        let response = InvokeResponse {
            binding_id: request.binding_id.clone(),
            operation_id: request.operation_id,
            result,
        };
        response.validate().map_err(map_contract_error)?;
        Ok(response)
    }

    async fn forward_invoke(
        &self,
        endpoint: &str,
        request: InvokeRequest,
    ) -> Result<InvokeResponse, InvokeError> {
        forward_invoke_with_client(&self.http, endpoint, request).await
    }

    async fn dispatch(&self, request: &InvokeRequest) -> Result<serde_json::Value, InvokeError> {
        match request.operation.as_str() {
            "kv.get" => {
                let key = param_str(&request.params, "key")?;
                reject_urlish(&request.params)?;
                let found = self
                    .kv
                    .get(&request.binding_id, key)
                    .await
                    .map_err(|_| InvokeError::Failed)?;
                Ok(found.map_or_else(
                    || serde_json::json!({"found": false}),
                    |bytes| {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        serde_json::json!({"found": true, "value": text})
                    },
                ))
            }
            "kv.put" => {
                let key = param_str(&request.params, "key")?;
                let value = param_str(&request.params, "value")?;
                reject_urlish(&request.params)?;
                let cas = request
                    .params
                    .get("cas")
                    .and_then(serde_json::Value::as_i64);
                let version = self
                    .kv
                    .put(&request.binding_id, key, value.as_bytes(), cas)
                    .await
                    .map_err(map_kv_put_error)?;
                Ok(serde_json::json!({"stored": true, "cas_version": version}))
            }
            "kv.delete" => {
                let key = param_str(&request.params, "key")?;
                reject_urlish(&request.params)?;
                let removed = self
                    .kv
                    .delete(&request.binding_id, key)
                    .await
                    .map_err(|_| InvokeError::Failed)?;
                Ok(serde_json::json!({"removed": removed}))
            }
            "connector.fetch" => {
                reject_urlish(&request.params)?;
                let name = param_str(&request.params, "connector")?;
                let path = request
                    .params
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("/");
                let injected = if let Some(reference) = request
                    .params
                    .get("secret")
                    .and_then(serde_json::Value::as_str)
                {
                    let (secret_path, _) = lazaret_domain::parse_secret_reference(reference)?;
                    self.connectors.authorize_secret(
                        name,
                        request.binding_id.as_str(),
                        secret_path,
                    )?;
                    Some(self.secrets.resolve(reference).await?)
                } else {
                    None
                };
                let body = self
                    .connectors
                    .fetch(name, path, injected.as_deref())
                    .await?;
                let text = String::from_utf8_lossy(&body).into_owned();
                Ok(serde_json::json!({"body": text}))
            }
            _ => Err(InvokeError::BadRequest("unknown operation".to_owned())),
        }
    }
}

fn map_contract_error(error: apparatus_contracts::ApparatusError) -> InvokeError {
    match error {
        apparatus_contracts::ApparatusError::PayloadTooLarge { .. } => InvokeError::PayloadTooLarge,
        other => InvokeError::BadRequest(stable_kv_reason(&other)),
    }
}

fn map_kv_put_error(error: apparatus_contracts::ApparatusError) -> InvokeError {
    match error {
        apparatus_contracts::ApparatusError::PayloadTooLarge { .. } => InvokeError::PayloadTooLarge,
        apparatus_contracts::ApparatusError::InvalidOperation { ref reason }
            if reason == "kv store failed" || reason.starts_with("kv store failed:") =>
        {
            InvokeError::Failed
        }
        apparatus_contracts::ApparatusError::InvalidOperation { reason }
        | apparatus_contracts::ApparatusError::InvalidId { reason } => {
            InvokeError::BadRequest(reason)
        }
        _ => InvokeError::Failed,
    }
}

fn stable_kv_reason(error: &apparatus_contracts::ApparatusError) -> String {
    match error {
        apparatus_contracts::ApparatusError::InvalidOperation { reason }
        | apparatus_contracts::ApparatusError::InvalidId { reason } => reason.clone(),
        other => other.to_string(),
    }
}

fn capability_for_operation(operation: &str) -> Result<Capability, InvokeError> {
    match operation {
        "kv.get" => Ok(Capability::StorageKvRead),
        "kv.put" | "kv.delete" => Ok(Capability::StorageKvWrite),
        "connector.fetch" => Ok(Capability::ConnectorFetch),
        other => Err(InvokeError::BadRequest(format!(
            "unknown operation {other}"
        ))),
    }
}

fn param_str<'a>(params: &'a serde_json::Value, field: &str) -> Result<&'a str, InvokeError> {
    params
        .get(field)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| InvokeError::BadRequest(format!("params must carry {field}")))
}

fn reject_urlish(params: &serde_json::Value) -> Result<(), InvokeError> {
    let Some(obj) = params.as_object() else {
        return Ok(());
    };
    for (key, value) in obj {
        let lowered = key.to_ascii_lowercase();
        if lowered.contains("url") || lowered == "fetchinternal" || lowered.contains("href") {
            return Err(InvokeError::BadRequest("raw url rejected".to_owned()));
        }
        if let Some(text) = value.as_str() {
            if text.contains("://") || text.eq_ignore_ascii_case("fetchInternal") {
                return Err(InvokeError::BadRequest("raw url rejected".to_owned()));
            }
        }
    }
    Ok(())
}

/// Documented P0 path reused by Lazaret HTTP.
#[must_use]
pub const fn invoke_path() -> &'static str {
    INVOKE_PATH
}

fn build_invoke_http_client() -> Result<reqwest::Client, InvokeError> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| InvokeError::Failed)
}

fn plugin_invoke_url(endpoint: &str) -> String {
    format!("{}{INVOKE_PATH}", endpoint.trim_end_matches('/'))
}

async fn forward_invoke_with_client(
    http: &reqwest::Client,
    endpoint: &str,
    request: InvokeRequest,
) -> Result<InvokeResponse, InvokeError> {
    let url = plugin_invoke_url(endpoint);
    let mut response = http
        .post(&url)
        .json(&request)
        .send()
        .await
        .map_err(|_| InvokeError::Failed)?;
    if !response.status().is_success() {
        return Err(InvokeError::Failed);
    }
    if response
        .content_length()
        .is_some_and(|len| usize::try_from(len).is_ok_and(|n| n > MAX_PAYLOAD_BYTES))
    {
        return Err(InvokeError::PayloadTooLarge);
    }
    let mut raw = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| InvokeError::Failed)? {
        if raw.len().saturating_add(chunk.len()) > MAX_PAYLOAD_BYTES {
            return Err(InvokeError::PayloadTooLarge);
        }
        raw.extend_from_slice(&chunk);
    }
    let body: InvokeResponse = serde_json::from_slice(&raw).map_err(|_| InvokeError::Failed)?;
    body.validate().map_err(map_contract_error)?;
    if body.binding_id != request.binding_id || body.operation_id != request.operation_id {
        return Err(InvokeError::Failed);
    }
    Ok(body)
}

#[cfg(test)]
mod plugin_dns_tests {
    use super::{
        plugin_dns_endpoint, plugin_dns_endpoint_in_namespace, NamespacedDigestDnsPluginLocator,
    };

    const DIGEST: &str = "sha256:98ba747fc572de29d76dfd08f92537782bf0353b652adcace10200020ee560cf";

    #[test]
    fn formula_matches_pod_name_32_hex() {
        assert_eq!(
            plugin_dns_endpoint(DIGEST).as_deref(),
            Some("http://plugin-98ba747fc572de29d76dfd08f9253778.apparatus-plugins.svc:8080")
        );
    }

    #[test]
    fn rejects_short_or_non_hex() {
        assert!(plugin_dns_endpoint("sha256:abc").is_none());
        assert!(plugin_dns_endpoint("latest").is_none());
    }

    #[test]
    fn rejects_invalid_namespace_without_normalizing() {
        for namespace in [
            "", "Mixed", "a.b", "ns/path", "ns:8080", "-ns", "ns-", " ns ",
        ] {
            assert!(NamespacedDigestDnsPluginLocator::try_new(namespace).is_err());
        }
        assert!(NamespacedDigestDnsPluginLocator::try_new("a".repeat(64)).is_err());
        assert!(NamespacedDigestDnsPluginLocator::try_new("a".repeat(63)).is_ok());
        assert!(NamespacedDigestDnsPluginLocator::try_new("a").is_ok());
    }

    #[test]
    fn custom_namespace_uses_release_digest() {
        let locator = NamespacedDigestDnsPluginLocator::try_new("aiforall-local-plugins")
            .expect("valid namespace");
        assert_eq!(
            plugin_dns_endpoint_in_namespace(DIGEST, &locator.namespace).as_deref(),
            Some("http://plugin-98ba747fc572de29d76dfd08f9253778.aiforall-local-plugins.svc:8080")
        );
        assert!(plugin_dns_endpoint_in_namespace("binding-id", &locator.namespace).is_none());
    }

    #[test]
    fn hardened_invoke_http_client_builds() {
        assert!(super::build_invoke_http_client().is_ok());
    }

    async fn serve_once(body: Vec<u8>, omit_content_length: bool) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut req_buf = [0_u8; 4096];
            let _ = sock.read(&mut req_buf).await;
            let header = if omit_content_length {
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
            };
            let _ = sock.write_all(header.as_bytes()).await;
            let _ = sock.write_all(&body).await;
            let _ = sock.shutdown().await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn forward_invoke_rejects_oversized_and_mismatched_plugin_responses() {
        use super::{build_invoke_http_client, forward_invoke_with_client, InvokeError};
        use apparatus_contracts::{
            new_operation_id, BindingId, InvokeRequest, InvokeResponse, MAX_PAYLOAD_BYTES,
        };
        use uuid::Uuid;

        let http = build_invoke_http_client().expect("http client");
        let binding_a: BindingId = Uuid::new_v4().to_string().parse().expect("binding a");
        let binding_b: BindingId = Uuid::new_v4().to_string().parse().expect("binding b");
        let req = InvokeRequest {
            binding_id: binding_a.clone(),
            operation_id: new_operation_id(),
            operation: "kv.get".into(),
            params: serde_json::json!({"key": "k"}),
        };

        let huge_ep = serve_once(vec![b'x'; MAX_PAYLOAD_BYTES + 1], false).await;
        assert!(matches!(
            forward_invoke_with_client(&http, &huge_ep, req.clone()).await,
            Err(InvokeError::PayloadTooLarge)
        ));

        let streamed_huge_ep = serve_once(vec![b'x'; MAX_PAYLOAD_BYTES + 1], true).await;
        assert!(matches!(
            forward_invoke_with_client(&http, &streamed_huge_ep, req.clone()).await,
            Err(InvokeError::PayloadTooLarge)
        ));

        let forged = InvokeResponse {
            binding_id: binding_b,
            operation_id: req.operation_id,
            result: serde_json::json!({"found": false}),
        };
        let forged_ep = serve_once(serde_json::to_vec(&forged).expect("json"), false).await;
        assert!(matches!(
            forward_invoke_with_client(&http, &forged_ep, req.clone()).await,
            Err(InvokeError::Failed)
        ));

        let valid = InvokeResponse {
            binding_id: binding_a,
            operation_id: req.operation_id,
            result: serde_json::json!({"found": false}),
        };
        let ok_ep = serve_once(serde_json::to_vec(&valid).expect("json"), false).await;
        assert!(forward_invoke_with_client(&http, &ok_ep, req).await.is_ok());
    }
}
