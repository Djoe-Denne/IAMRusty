//! Positive mesh transport through the real `GetUserCommand` handler over TLS 1.3 mTLS.
use super::{response_policy, ADMITTED_BROWSER_SESSION};
use axum::{extract::Request, http::StatusCode, middleware, Extension, Router};
use iam_application::{
    command::{
        user::{GetUserCommand, GetUserCommandHandler, UserErrorMapper},
        CommandRegistryBuilder, GenericCommandService,
    },
    usecase::user::{UserError, UserProfile, UserUseCase},
};
use iam_domain::{entity::user::User, service::user_service::ProfilePatch};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use rustycog::{
    config::{AuthConfig, JwtAuthConfig, MeshAuthConfig, ServerConfig},
    http::{
        start_workload_router_owned, AppState, HttpShutdownBudget, PeerClientCertificate,
        RouteBuilder, UserIdExtractor,
    },
    permission::InMemoryPermissionChecker,
};
use serde_json::json;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::Instant,
};
use tokio_rustls::TlsConnector;
use tower::ServiceExt;

const ISSUER: &str = "https://browser-command.example.invalid/iam";

struct AccountFixture {
    user: User,
    reads: AtomicUsize,
}

#[async_trait::async_trait]
impl UserUseCase for AccountFixture {
    async fn get_user(&self, id: uuid::Uuid) -> Result<UserProfile, UserError> {
        assert_eq!(id, self.user.id);
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(UserProfile {
            user: self.user.clone(),
            email: Some("command@example.invalid".into()),
            github_linked: true,
        })
    }

    async fn patch_profile(
        &self,
        _: uuid::Uuid,
        _: ProfilePatch,
    ) -> Result<UserProfile, UserError> {
        Err(UserError::RepositoryError("unexpected mutation".into()))
    }
}

fn account_router(fixture: Arc<AccountFixture>) -> Router {
    let registry = CommandRegistryBuilder::new()
        .register::<GetUserCommand, _>(
            "get_user".into(),
            Arc::new(GetUserCommandHandler::new(fixture)),
            Arc::new(UserErrorMapper),
        )
        .build();
    let auth = AuthConfig {
        jwt: JwtAuthConfig {
            platform_issuer: Some(ISSUER.into()),
            allow_historical_platform_issuer: Some(false),
            audience: Some("fixture".into()),
            jwks_url: Some("http://127.0.0.1:9/iam/.well-known/jwks.json".into()),
            ..JwtAuthConfig::default()
        },
        mesh: MeshAuthConfig {
            trusted_gateway_san: "envoy-mesh".into(),
        },
        ..AuthConfig::default()
    };
    let state = AppState::new(
        Arc::new(GenericCommandService::new(Arc::new(registry))),
        UserIdExtractor::new(auth).expect("fixture verifier"),
        Arc::new(InMemoryPermissionChecker::new()),
    );
    crate::replicated_browser_routes(RouteBuilder::new(state))
        .into_router()
        .layer(Extension(
            crate::PlatformIssuer::new(ISSUER.into()).expect("issuer"),
        ))
        .layer(middleware::from_fn(response_policy))
}

struct LoopbackPki {
    dir: PathBuf,
    ca_der: CertificateDer<'static>,
    server_cert_path: String,
    server_key_path: String,
    ca_path: String,
    ca: Certificate,
    ca_key: KeyPair,
}

impl Drop for LoopbackPki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl LoopbackPki {
    fn new(tag: &str) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let dir = std::env::temp_dir().join(format!("iam-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("pki temp dir");
        let mut ca_params = CertificateParams::new(Vec::new()).expect("ca params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "iam-test-ca");
        ca_params.key_usages.push(KeyUsagePurpose::KeyCertSign);
        let ca_key = KeyPair::generate().expect("ca key");
        let ca = ca_params.self_signed(&ca_key).expect("ca cert");
        let (server, server_key) = sign_leaf(
            "iam-service",
            ExtendedKeyUsagePurpose::ServerAuth,
            &ca,
            &ca_key,
        );
        let write = |name: &str, pem: &str| -> String {
            let p = dir.join(name);
            std::fs::write(&p, pem).expect("write pem");
            p.to_string_lossy().into_owned()
        };
        let ca_der = ca.der().clone();
        Self {
            server_cert_path: write("server.crt", &server.pem()),
            server_key_path: write("server.key", &server_key.serialize_pem()),
            ca_path: write("ca.crt", &ca.pem()),
            ca_der,
            ca,
            ca_key,
            dir,
        }
    }

    fn client_cert(&self, san: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let (cert, key) = sign_leaf(
            san,
            ExtendedKeyUsagePurpose::ClientAuth,
            &self.ca,
            &self.ca_key,
        );
        (
            cert.der().clone(),
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
    }

    fn server_config(&self) -> ServerConfig {
        ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: true,
            tls_port: 0,
            tls_cert_path: self.server_cert_path.clone(),
            tls_key_path: self.server_key_path.clone(),
            tls_client_ca_path: self.ca_path.clone(),
            tls_require_client_cert: true,
        }
    }
}

fn sign_leaf(
    san: &str,
    eku: ExtendedKeyUsagePurpose,
    ca: &Certificate,
    ca_key: &KeyPair,
) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec![san.to_owned()]).expect("leaf params");
    let now = x509_parser::time::ASN1Time::now().to_datetime();
    params.not_before = now - Duration::from_secs(30);
    params.not_after = params.not_before + Duration::from_secs(3600);
    params.distinguished_name.push(DnType::CommonName, san);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.extended_key_usages.push(eku);
    let key = KeyPair::generate().expect("leaf key");
    (
        params.signed_by(&key, ca, ca_key).expect("signed leaf"),
        key,
    )
}

pub async fn mtls_get(
    addr: SocketAddr,
    ca_der: CertificateDer<'static>,
    client: (CertificateDer<'static>, PrivateKeyDer<'static>),
    raw_http: &str,
) -> (u16, String, String) {
    let mut roots = RootCertStore::empty();
    roots.add(ca_der).expect("add ca");
    let config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .expect("tls13")
    .with_root_certificates(roots)
    .with_client_auth_cert(vec![client.0], client.1)
    .expect("client auth");
    let stream = TcpStream::connect(addr).await.expect("connect");
    let server_name = ServerName::try_from("iam-service").expect("sni");
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(server_name, stream)
        .await
        .expect("tls handshake");
    tls.write_all(raw_http.as_bytes()).await.expect("write req");
    tls.flush().await.expect("flush req");
    let mut buf = Vec::new();
    let _ = tls.read_to_end(&mut buf).await;
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (code, head.to_owned(), body.to_owned())
}

#[tokio::test]
async fn replicated_account_executes_registered_get_user_and_returns_safe_profile() {
    let fixture = Arc::new(AccountFixture {
        user: User::new("meshaccount".into(), None),
        reads: AtomicUsize::new(0),
    });
    let pki = LoopbackPki::new("acct");
    let router = account_router(fixture.clone());

    // Forged public extension without TLS 1.3 VerifiedPeer is rejected by provenance guard.
    let mut forged = Request::get("/api/browser/account")
        .header("x-principal-iss", ISSUER)
        .header("x-principal-sub", fixture.user.id.to_string())
        .header(ADMITTED_BROWSER_SESSION, "verified")
        .body(axum::body::Body::empty())
        .expect("forged request");
    forged.extensions_mut().insert(PeerClientCertificate {
        der: pki.client_cert("envoy-mesh").0.to_vec(),
    });
    assert_eq!(
        router.clone().oneshot(forged).await.expect("resp").status(),
        StatusCode::FORBIDDEN
    );

    let (mut server, _reload) =
        start_workload_router_owned(router, pki.server_config(), "iam-service", &pki.ca_path)
            .await
            .expect("workload server");
    let addr = server.local_addrs()[0];
    let req = format!(
        "GET /api/browser/account HTTP/1.1\r\nHost: iam-service\r\n\
         x-principal-iss: {ISSUER}\r\nx-principal-sub: {}\r\n\
         {ADMITTED_BROWSER_SESSION}: verified\r\nConnection: close\r\n\r\n",
        fixture.user.id
    );
    let (status, head, body) = mtls_get(
        addr,
        pki.ca_der.clone(),
        pki.client_cert("envoy-mesh"),
        &req,
    )
    .await;
    let now = Instant::now();
    server.request_shutdown(
        HttpShutdownBudget::new(
            now + Duration::from_millis(50),
            now + Duration::from_secs(2),
        )
        .expect("budget"),
    );
    server.join().await.expect("clean shutdown");

    assert_eq!(status, 200);
    assert_eq!(fixture.reads.load(Ordering::SeqCst), 1);
    assert!(head
        .to_ascii_lowercase()
        .contains("cache-control: no-store"));
    let actual: serde_json::Value = serde_json::from_str(&body).expect("safe account JSON");
    assert_eq!(
        actual,
        json!({
            "id": fixture.user.id.to_string(), "username": "meshaccount",
            "email": "command@example.invalid", "avatar_url": null, "github_linked": true,
        })
    );
    let _ = Path::new(&pki.ca_path);
}
