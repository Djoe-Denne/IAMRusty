//! HTTPS + mTLS client registering single-use enrollment nonces with Lazaret
//! (`POST /lazaret/internal/enrollment-nonces`) and injecting projected SA token
//! + Downward API pod UID into plugin `PodSpec`s.

use std::path::Path;
use std::time::Duration;

use k8s_openapi::api::core::v1::{
    EnvVar, EnvVarSource, ObjectFieldSelector, PodSpec, ProjectedVolumeSource,
    ServiceAccountTokenProjection, Volume, VolumeMount, VolumeProjection,
};
use serde::Serialize;
use uuid::Uuid;

use crate::controller::ControllerError;

/// Projected `ServiceAccount` token audience expected by Lazaret `/enroll`.
pub const LAZARET_ENROLL_AUDIENCE: &str = "lazaret-enroll";
/// Projected `ServiceAccount` token volume name on plugin pods.
pub const ENROLL_TOKEN_VOLUME: &str = "lazaret-enroll-token";
/// Projected `ServiceAccount` token mount directory on plugin pods.
pub const ENROLL_TOKEN_DIR: &str = "/var/run/secrets/lazaret-enroll";
/// Projected `ServiceAccount` token path inside plugin pods.
pub const ENROLL_TOKEN_PATH: &str = "/var/run/secrets/lazaret-enroll/token";
/// Default single-use enrollment nonce TTL in seconds.
pub const DEFAULT_NONCE_TTL_SECS: u64 = 300;
/// Maximum single-use enrollment nonce TTL accepted by Lazaret.
pub const MAX_NONCE_TTL_SECS: u64 = 600;

/// Strict HTTPS + mTLS client for Lazaret's internal enrollment-nonce endpoint.
#[derive(Clone)]
pub struct EnrollmentNonceClient {
    url: String,
    ttl_secs: u64,
    client: reqwest::Client,
}

#[derive(Serialize)]
struct RegisterNoncePayload<'a> {
    nonce: &'a str,
    binding: Uuid,
    generation: i64,
    pod_uid: Uuid,
    ttl_secs: u64,
}

impl EnrollmentNonceClient {
    /// Load configuration from environment. Returns `Ok(None)` when all nonce
    /// environment variables are unset, and errors on partial or invalid config.
    ///
    /// # Errors
    /// Returns [`ControllerError`] for partial, non-HTTPS, or unreadable mTLS material.
    pub fn from_env() -> Result<Option<Self>, ControllerError> {
        let url = std::env::var("APPARATUS_LAZARET_NONCE_URL").ok();
        let ca_file = std::env::var("APPARATUS_LAZARET_NONCE_CA_FILE").ok();
        let identity_file = std::env::var("APPARATUS_LAZARET_NONCE_IDENTITY_FILE").ok();
        match (url, ca_file, identity_file) {
            (None, None, None) => Ok(None),
            (Some(url), Some(ca), Some(identity)) => {
                let ttl_secs = match std::env::var("APPARATUS_LAZARET_NONCE_TTL_SECS") {
                    Ok(raw) => raw.trim().parse::<u64>().map_err(|_| {
                        ControllerError::new("invalid APPARATUS_LAZARET_NONCE_TTL_SECS")
                    })?,
                    Err(std::env::VarError::NotPresent) => DEFAULT_NONCE_TTL_SECS,
                    Err(_) => {
                        return Err(ControllerError::new(
                            "unreadable APPARATUS_LAZARET_NONCE_TTL_SECS",
                        ));
                    }
                };
                Self::from_pem_files(&url, Path::new(&ca), Path::new(&identity), ttl_secs).map(Some)
            }
            _ => Err(ControllerError::new(
                "incomplete Lazaret enrollment nonce mTLS configuration",
            )),
        }
    }

    /// Build a client pinned to an explicit HTTPS URL, PEM CA bundle, and PEM client identity.
    ///
    /// # Errors
    /// Rejects non-HTTPS URLs, malformed TTLs, or invalid/unreadable PEM files.
    pub fn from_pem_files(
        url: &str,
        ca_file: &Path,
        identity_file: &Path,
        ttl_secs: u64,
    ) -> Result<Self, ControllerError> {
        let ca_pem = std::fs::read(ca_file)
            .map_err(|e| ControllerError::new(format!("read Lazaret nonce CA: {e}")))?;
        let identity_pem = std::fs::read(identity_file)
            .map_err(|e| ControllerError::new(format!("read Lazaret nonce identity: {e}")))?;
        Self::from_pem(url, &ca_pem, &identity_pem, ttl_secs)
    }

    /// Build a client from in-memory PEM bundles (HTTPS + strict mTLS, no proxy, no redirect).
    ///
    /// # Errors
    /// Rejects non-HTTPS URLs, malformed TTLs, or invalid PEM material.
    pub fn from_pem(
        url: &str,
        ca_pem: &[u8],
        identity_pem: &[u8],
        ttl_secs: u64,
    ) -> Result<Self, ControllerError> {
        let validated_url = validate_https_endpoint(url)?;
        if ttl_secs == 0 || ttl_secs > MAX_NONCE_TTL_SECS {
            return Err(ControllerError::new(
                "Lazaret enrollment nonce TTL must be within 1..=600 seconds",
            ));
        }
        let certs = reqwest::Certificate::from_pem_bundle(ca_pem)
            .map_err(|e| ControllerError::new(format!("invalid Lazaret nonce CA PEM: {e}")))?;
        if certs.is_empty() {
            return Err(ControllerError::new("empty Lazaret nonce CA bundle"));
        }
        let identity = reqwest::Identity::from_pem(identity_pem)
            .map_err(|e| ControllerError::new(format!("invalid Lazaret nonce identity: {e}")))?;
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .identity(identity);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
        let client = builder
            .build()
            .map_err(|e| ControllerError::new(format!("build Lazaret nonce client: {e}")))?;
        Ok(Self {
            url: validated_url,
            ttl_secs,
            client,
        })
    }

    /// Register a single-use enrollment nonce with Lazaret for `(binding, generation, pod_uid)`.
    ///
    /// # Errors
    /// Returns [`ControllerError`] if the HTTP transport fails or Lazaret does not return `204`.
    pub async fn register(
        &self,
        nonce: &str,
        binding: Uuid,
        generation: i64,
        pod_uid: Uuid,
    ) -> Result<(), ControllerError> {
        let payload = RegisterNoncePayload {
            nonce,
            binding,
            generation,
            pod_uid,
            ttl_secs: self.ttl_secs,
        };
        let response = self
            .client
            .post(&self.url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ControllerError::new(format!("register Lazaret nonce: {e}")))?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(ControllerError::new(format!(
                "Lazaret nonce registration rejected with HTTP {}",
                response.status().as_u16()
            )));
        }
        Ok(())
    }
}

/// Generate a 64-hex CSPRNG single-use enrollment nonce (244 bits OS entropy).
#[must_use]
pub fn generate_enrollment_nonce() -> String {
    format!("{:x}{:x}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Inject the operator nonce, Downward API `metadata.uid`, and projected
/// `ServiceAccount` token (`audience = lazaret-enroll`) into a plugin `PodSpec`.
///
/// # Errors
/// Returns [`ControllerError`] if the plugin container is missing or conflicts with reserved mounts.
pub fn inject_enrollment_attestation(
    spec: &mut PodSpec,
    nonce: &str,
) -> Result<(), ControllerError> {
    if spec
        .volumes
        .as_ref()
        .is_some_and(|vols| vols.iter().any(|v| v.name == ENROLL_TOKEN_VOLUME))
    {
        return Err(ControllerError::new(
            "plugin artifact conflicts with reserved enrollment token volume",
        ));
    }
    let container = spec
        .containers
        .first_mut()
        .ok_or_else(|| ControllerError::new("plugin container missing"))?;
    let mounts = container.volume_mounts.get_or_insert_with(Vec::new);
    if mounts
        .iter()
        .any(|m| m.name == ENROLL_TOKEN_VOLUME || m.mount_path == ENROLL_TOKEN_DIR)
    {
        return Err(ControllerError::new(
            "plugin artifact conflicts with reserved enrollment token mount",
        ));
    }
    mounts.push(VolumeMount {
        name: ENROLL_TOKEN_VOLUME.to_owned(),
        mount_path: ENROLL_TOKEN_DIR.to_owned(),
        read_only: Some(true),
        ..VolumeMount::default()
    });
    let env = container.env.get_or_insert_with(Vec::new);
    upsert_literal_env(env, "LAZARET_ENROLL_NONCE", nonce.to_owned());
    upsert_literal_env(
        env,
        "LAZARET_ENROLL_SA_TOKEN_PATH",
        ENROLL_TOKEN_PATH.to_owned(),
    );
    upsert_pod_uid_env(env);
    spec.volumes.get_or_insert_with(Vec::new).push(Volume {
        name: ENROLL_TOKEN_VOLUME.to_owned(),
        projected: Some(ProjectedVolumeSource {
            default_mode: Some(0o400),
            sources: Some(vec![VolumeProjection {
                service_account_token: Some(ServiceAccountTokenProjection {
                    audience: Some(LAZARET_ENROLL_AUDIENCE.to_owned()),
                    expiration_seconds: Some(600),
                    path: "token".to_owned(),
                }),
                ..VolumeProjection::default()
            }]),
        }),
        ..Volume::default()
    });
    Ok(())
}

fn upsert_literal_env(env: &mut Vec<EnvVar>, name: &str, value: String) {
    if let Some(existing) = env.iter_mut().find(|item| item.name == name) {
        existing.value = Some(value);
        existing.value_from = None;
        return;
    }
    env.push(EnvVar {
        name: name.to_owned(),
        value: Some(value),
        ..EnvVar::default()
    });
}

fn upsert_pod_uid_env(env: &mut Vec<EnvVar>) {
    let field_ref = Some(EnvVarSource {
        field_ref: Some(ObjectFieldSelector {
            field_path: "metadata.uid".to_owned(),
            ..ObjectFieldSelector::default()
        }),
        ..EnvVarSource::default()
    });
    if let Some(existing) = env
        .iter_mut()
        .find(|item| item.name == "LAZARET_ENROLL_POD_UID")
    {
        existing.value = None;
        existing.value_from = field_ref;
        return;
    }
    env.push(EnvVar {
        name: "LAZARET_ENROLL_POD_UID".to_owned(),
        value: None,
        value_from: field_ref,
    });
}

fn validate_https_endpoint(raw: &str) -> Result<String, ControllerError> {
    let trimmed = raw.trim();
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| ControllerError::new("invalid Lazaret enrollment nonce URL"))?;
    if parsed.scheme() != "https"
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(ControllerError::new(
            "Lazaret enrollment nonce URL must be bare https:// without userinfo",
        ));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::Container;
    use lazaret_http::{
        with_operator_nonces, DEFAULT_OPERATOR_PEER_SAN, INTERNAL_ENROLLMENT_NONCES_PATH,
    };
    use lazaret_infra::attestation::OperatorNonceStore;
    use rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
        KeyUsagePurpose, SanType,
    };
    use rustycog::config::ServerConfig;
    use std::sync::Arc;

    fn short_lived_leaf(
        ca_key: &KeyPair,
        ca_cert: &rcgen::Certificate,
        san: &str,
        eku: ExtendedKeyUsagePurpose,
    ) -> (String, String) {
        let mut params = CertificateParams::default();
        let now = std::time::SystemTime::now();
        params.not_before = (now - Duration::from_mins(1)).into();
        params.not_after = (now + Duration::from_mins(30)).into();
        params.subject_alt_names = vec![
            SanType::DnsName(san.try_into().expect("dns san")),
            SanType::IpAddress(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        ];
        params.extended_key_usages = vec![eku];
        let leaf_key = KeyPair::generate().expect("leaf key");
        let cert = params
            .signed_by(&leaf_key, ca_cert, ca_key)
            .expect("sign leaf");
        (cert.pem(), leaf_key.serialize_pem())
    }

    fn test_ca() -> (KeyPair, rcgen::Certificate) {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let key = KeyPair::generate().expect("ca key");
        let cert = params.self_signed(&key).expect("self signed ca");
        (key, cert)
    }

    #[test]
    fn injects_projected_sa_token_downward_pod_uid_and_nonce() {
        let mut spec = PodSpec {
            containers: vec![Container {
                name: "plugin".to_owned(),
                ..Container::default()
            }],
            ..PodSpec::default()
        };
        let nonce = generate_enrollment_nonce();
        assert_eq!(nonce.len(), 64);
        inject_enrollment_attestation(&mut spec, &nonce).expect("inject");
        let env = spec.containers[0].env.as_ref().expect("env");
        assert!(env
            .iter()
            .any(|e| e.name == "LAZARET_ENROLL_NONCE" && e.value.as_deref() == Some(&nonce)));
        assert!(env.iter().any(|e| {
            e.name == "LAZARET_ENROLL_POD_UID"
                && e.value_from
                    .as_ref()
                    .and_then(|v| v.field_ref.as_ref())
                    .is_some_and(|f| f.field_path == "metadata.uid")
        }));
        let vol = &spec.volumes.as_ref().expect("volumes")[0];
        let token = vol
            .projected
            .as_ref()
            .and_then(|p| p.sources.as_ref())
            .and_then(|s| s[0].service_account_token.as_ref())
            .expect("projected sa token");
        assert_eq!(token.audience.as_deref(), Some(LAZARET_ENROLL_AUDIENCE));
        assert_eq!(token.expiration_seconds, Some(600));
        assert!(inject_enrollment_attestation(&mut spec, &nonce).is_err());
    }

    #[tokio::test]
    async fn mtls_nonce_registration_accepts_operator_san_and_rejects_gateway_or_other_peers() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (ca_key, ca_cert) = test_ca();
        let (srv_cert, srv_key) = short_lived_leaf(
            &ca_key,
            &ca_cert,
            "localhost",
            ExtendedKeyUsagePurpose::ServerAuth,
        );
        let (op_cert, op_key) = short_lived_leaf(
            &ca_key,
            &ca_cert,
            DEFAULT_OPERATOR_PEER_SAN,
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        let (gw_cert, gw_key) = short_lived_leaf(
            &ca_key,
            &ca_cert,
            "envoy-mesh",
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let ca_path = dir.path().join("ca.crt");
        let srv_cert_path = dir.path().join("srv.crt");
        let srv_key_path = dir.path().join("srv.key");
        std::fs::write(&ca_path, ca_cert.pem()).expect("write ca");
        std::fs::write(&srv_cert_path, &srv_cert).expect("write srv cert");
        std::fs::write(&srv_key_path, &srv_key).expect("write srv key");

        let store = Arc::new(OperatorNonceStore::new());
        let router = with_operator_nonces(
            axum::Router::new(),
            store.clone(),
            DEFAULT_OPERATOR_PEER_SAN,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        let cfg = ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: true,
            tls_port: port,
            tls_cert_path: srv_cert_path.to_string_lossy().into_owned(),
            tls_key_path: srv_key_path.to_string_lossy().into_owned(),
            tls_client_ca_path: ca_path.to_string_lossy().into_owned(),
            tls_require_client_cert: true,
        };
        let server = tokio::spawn(async move { rustycog::http::serve_router(router, cfg).await });
        tokio::time::sleep(Duration::from_millis(150)).await;

        let url = format!("https://127.0.0.1:{port}{INTERNAL_ENROLLMENT_NONCES_PATH}");
        let (binding, pod_uid) = (Uuid::new_v4(), Uuid::new_v4());
        let nonce = generate_enrollment_nonce();

        let gw_identity = format!("{gw_cert}\n{gw_key}");
        let gw_client = EnrollmentNonceClient::from_pem(
            &url,
            ca_cert.pem().as_bytes(),
            gw_identity.as_bytes(),
            60,
        )
        .expect("gateway client");
        assert!(gw_client
            .register(&nonce, binding, 1, pod_uid)
            .await
            .is_err());

        let op_identity = format!("{op_cert}\n{op_key}");
        let op_client = EnrollmentNonceClient::from_pem(
            &url,
            ca_cert.pem().as_bytes(),
            op_identity.as_bytes(),
            60,
        )
        .expect("operator client");
        op_client
            .register(&nonce, binding, 1, pod_uid)
            .await
            .expect("operator SAN registers nonce");
        store
            .consume(&nonce, binding, 1, pod_uid)
            .expect("registered nonce consumable once");
        assert!(store.consume(&nonce, binding, 1, pod_uid).is_err());
        server.abort();
    }
}
