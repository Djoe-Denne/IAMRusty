//! Test-only downstream transport. A loopback listener uses the production
//! mTLS and principal middleware; the client stands in for a gateway that has
//! already admitted a browser session.

use anyhow::{ensure, Context};
use axum::Router;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use reqwest::{Client, RequestBuilder};
use rustycog::{
    config::{AuthConfig, ServerConfig},
    http::{start_router_owned, OwnedHttpServer},
};
use uuid::Uuid;

pub const PLATFORM_ISSUER: &str = "http://127.0.0.1:8081/iam";
const GATEWAY_SAN: &str = "envoy-mesh";

/// Configure the application to trust the local test gateway.
///
/// # Errors
///
/// Returns an error if the application has a different platform issuer.
pub fn configure(auth: &mut AuthConfig) -> anyhow::Result<()> {
    ensure!(
        auth.jwt.platform_issuer.as_deref() == Some(PLATFORM_ISSUER),
        "the test gateway and application must use the same platform issuer"
    );
    auth.mesh.trusted_gateway_san = GATEWAY_SAN.into();
    Ok(())
}

pub fn admitted(request: RequestBuilder, subject: Uuid) -> RequestBuilder {
    admitted_with_step_up(request, subject, Some(chrono::Utc::now().timestamp()))
}

pub fn admitted_with_step_up(
    request: RequestBuilder,
    subject: Uuid,
    step_up_unix_secs: Option<i64>,
) -> RequestBuilder {
    let builder = request
        .header("x-principal-iss", PLATFORM_ISSUER)
        .header("x-principal-sub", subject.to_string());
    match step_up_unix_secs {
        Some(ts) => builder.header("x-principal-step-up-verified-at", ts.to_string()),
        None => builder,
    }
}

/// Start an owned loopback listener and its matching gateway client.
///
/// # Errors
///
/// Returns an error if certificate creation, client setup, or listener startup fails.
pub async fn start(
    router: Router,
    service_prefix: &str,
) -> anyhow::Result<(OwnedHttpServer, String, Client)> {
    let files = tempfile::tempdir()?;
    let mut ca_params = CertificateParams::new(Vec::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate()?;
    let ca = ca_params.self_signed(&ca_key)?;
    let (server_cert, server_key) = leaf(
        "127.0.0.1",
        ExtendedKeyUsagePurpose::ServerAuth,
        &ca,
        &ca_key,
    )?;
    let (client_cert, client_key) = leaf(
        GATEWAY_SAN,
        ExtendedKeyUsagePurpose::ClientAuth,
        &ca,
        &ca_key,
    )?;
    let ca_pem = ca.pem();
    let identity = format!("{}{}", client_cert.pem(), client_key.serialize_pem());
    let client = Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(ca_pem.as_bytes())?)
        .identity(reqwest::Identity::from_pem(identity.as_bytes())?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let write = |name, pem: &str| -> anyhow::Result<String> {
        let path = files.path().join(name);
        std::fs::write(&path, pem)?;
        Ok(path.to_string_lossy().into_owned())
    };
    let config = ServerConfig {
        host: "127.0.0.1".into(),
        port: 0,
        tls_port: 0,
        tls_enabled: true,
        tls_require_client_cert: true,
        tls_cert_path: write("server.crt", &server_cert.pem())?,
        tls_key_path: write("server.key", &server_key.serialize_pem())?,
        tls_client_ca_path: write("ca.crt", &ca_pem)?,
    };
    let server = start_router_owned(router, config).await?;
    let addr = server
        .local_addrs()
        .into_iter()
        .next()
        .context("test gateway did not bind")?;
    Ok((server, format!("https://{addr}{service_prefix}"), client))
}

fn leaf(
    san: &str,
    usage: ExtendedKeyUsagePurpose,
    ca: &Certificate,
    ca_key: &KeyPair,
) -> anyhow::Result<(Certificate, KeyPair)> {
    let mut params = CertificateParams::new(vec![san.into()])?;
    let now = std::time::SystemTime::now();
    params.not_before = (now - std::time::Duration::from_secs(60)).into();
    params.not_after = (now + std::time::Duration::from_secs(3500)).into();
    params.extended_key_usages = vec![usage];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, ca, ca_key)?;
    Ok((cert, key))
}
