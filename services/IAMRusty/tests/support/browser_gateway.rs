//! Downstream route fixture: the real browser proves its account to IAM over
//! TLS. The stand-in then routes protected calls over a real loopback TLS 1.3
//! mTLS listener presenting a short-lived `envoy-mesh` client certificate.

use axum::{
    body::Body,
    http::{header, HeaderMap, Method},
    response::Response,
    Router,
};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use reqwest::Client;
use rustycog::{
    config::ServerConfig,
    http::{start_router_owned, OwnedHttpServer},
};
use serde_json::Value;
use tokio::sync::OnceCell;
use uuid::Uuid;

pub const GATEWAY_SAN: &str = "envoy-mesh";

pub struct AdmittedAccount {
    issuer: String,
    subject: Uuid,
}

impl AdmittedAccount {
    pub fn from_browser_read(issuer: &str, body: &Value) -> Self {
        let subject = body["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .expect("validated browser account UUID");
        Self {
            issuer: issuer.to_owned(),
            subject,
        }
    }

    pub const fn subject(&self) -> Uuid {
        self.subject
    }
}

struct MtlsGatewayRuntime {
    _server: OwnedHttpServer,
    _files: tempfile::TempDir,
    origin: String,
    gateway_client: Client,
    bare_client: Client,
}

pub struct BrowserGateway {
    router: Router,
    runtime: OnceCell<MtlsGatewayRuntime>,
}

fn short_lived_leaf(
    san: &str,
    usage: ExtendedKeyUsagePurpose,
    ca: &Certificate,
    ca_key: &KeyPair,
) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec![san.into()]).expect("leaf params");
    let now = std::time::SystemTime::now();
    params.not_before = (now - std::time::Duration::from_secs(60)).into();
    params.not_after = (now + std::time::Duration::from_secs(3500)).into();
    params.extended_key_usages = vec![usage];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    let key = KeyPair::generate().expect("leaf key");
    let cert = params.signed_by(&key, ca, ca_key).expect("sign leaf");
    (cert, key)
}

async fn start_mtls_runtime(router: Router) -> MtlsGatewayRuntime {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let files = tempfile::tempdir().expect("tempdir");
    let mut ca_params = CertificateParams::new(Vec::new()).expect("ca params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate().expect("ca key");
    let ca = ca_params.self_signed(&ca_key).expect("self-signed ca");
    let (srv_cert, srv_key) = short_lived_leaf(
        "127.0.0.1",
        ExtendedKeyUsagePurpose::ServerAuth,
        &ca,
        &ca_key,
    );
    let (gw_cert, gw_key) = short_lived_leaf(
        GATEWAY_SAN,
        ExtendedKeyUsagePurpose::ClientAuth,
        &ca,
        &ca_key,
    );
    let ca_pem = ca.pem();
    let identity = format!("{}{}", gw_cert.pem(), gw_key.serialize_pem());
    let root = reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("root cert");
    let gateway_client = Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(root.clone())
        .identity(reqwest::Identity::from_pem(identity.as_bytes()).expect("identity"))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("gateway client");
    let bare_client = Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(root)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("bare client");
    let write = |name: &str, pem: &str| -> String {
        let path = files.path().join(name);
        std::fs::write(&path, pem).expect("write pem");
        path.to_string_lossy().into_owned()
    };
    let config = ServerConfig {
        host: "127.0.0.1".into(),
        port: 0,
        tls_port: 0,
        tls_enabled: true,
        tls_require_client_cert: false,
        tls_cert_path: write("server.crt", &srv_cert.pem()),
        tls_key_path: write("server.key", &srv_key.serialize_pem()),
        tls_client_ca_path: write("ca.crt", &ca_pem),
    };
    let server = start_router_owned(router, config)
        .await
        .expect("start mTLS gateway listener");
    let addr = server.local_addrs()[0];
    MtlsGatewayRuntime {
        _server: server,
        _files: files,
        origin: format!("https://{addr}"),
        gateway_client,
        bare_client,
    }
}

impl BrowserGateway {
    pub fn for_listener(base: &str) -> Self {
        let port = url::Url::parse(base)
            .expect("fixture listener URL")
            .port()
            .expect("explicit fixture port");
        let router = crate::common::listener_leases()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|lease| lease.config.server.port == port)
            .expect("fixture-owned listener")
            .app
            .router();
        Self {
            router,
            runtime: OnceCell::new(),
        }
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        account: Option<&AdmittedAccount>,
        body: Option<Value>,
    ) -> Response {
        self.request_with_headers(method, path, account, body, HeaderMap::new())
            .await
    }

    pub async fn request_with_headers(
        &self,
        method: Method,
        path: &str,
        account: Option<&AdmittedAccount>,
        body: Option<Value>,
        headers: HeaderMap,
    ) -> Response {
        let rt = self
            .runtime
            .get_or_init(|| start_mtls_runtime(self.router.clone()))
            .await;
        let client = if account.is_some() {
            &rt.gateway_client
        } else {
            &rt.bare_client
        };
        let url = format!("{}{}", rt.origin, path);
        let mut req = client
            .request(method, url)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(account) = account {
            req = req
                .header("x-forwarded-for", "192.0.2.10")
                .header("x-principal-iss", &account.issuer)
                .header("x-principal-sub", account.subject.to_string());
            let has_explicit_step_up = headers.iter().any(|(name, _)| {
                name.as_str()
                    .eq_ignore_ascii_case("x-principal-step-up-verified-at")
            });
            if !has_explicit_step_up {
                req = req.header(
                    "x-principal-step-up-verified-at",
                    chrono::Utc::now().timestamp().to_string(),
                );
            }
        }
        for (name, value) in &headers {
            req = req.header(name, value);
        }
        if let Some(json) = body {
            req = req.body(json.to_string());
        }
        let resp = req.send().await.expect("mTLS gateway response");
        let status = resp.status();
        let resp_headers = resp.headers().clone();
        let bytes = resp.bytes().await.expect("mTLS gateway body");
        let mut builder = Response::builder().status(status);
        for (name, value) in &resp_headers {
            builder = builder.header(name, value);
        }
        builder.body(Body::from(bytes)).expect("axum response")
    }
}
