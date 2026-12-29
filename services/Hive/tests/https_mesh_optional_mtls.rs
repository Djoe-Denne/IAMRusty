//! T14b — Hive dual-bind HTTP+HTTPS with optional mesh client CA (no docker).

use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hive_http::{create_prefixed_router, SERVICE_PREFIX};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use readiness::ReadinessProbe;
use rustycog::command::{CommandRegistry, GenericCommandService};
use rustycog::config::ServerConfig;
use rustycog::http::{serve_router, AppState, UserIdExtractor};
use rustycog::permission::{InMemoryPermissionChecker, PermissionChecker};

struct TestPki {
    _dir: tempfile::TempDir,
    server_cert_path: String,
    server_key_path: String,
    client_ca_path: String,
    client_cert_path: String,
    client_key_path: String,
    client_identity_pem: Vec<u8>,
    client_der: Vec<u8>,
    foreign_identity_pem: Vec<u8>,
}

fn install_crypto() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn new_ca(common_name: &str) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.key_usages.push(KeyUsagePurpose::KeyCertSign);
    params.key_usages.push(KeyUsagePurpose::CrlSign);
    let key_pair = KeyPair::generate().unwrap();
    (params.self_signed(&key_pair).unwrap(), key_pair)
}

fn new_end_entity(
    sans: Vec<String>,
    common_name: &str,
    eku: ExtendedKeyUsagePurpose,
    issuer: Option<(&Certificate, &KeyPair)>,
) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(sans).unwrap();
    let now = std::time::SystemTime::now();
    params.not_before = (now - std::time::Duration::from_secs(60)).into();
    params.not_after = (now + std::time::Duration::from_secs(3500)).into();
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.extended_key_usages.push(eku);
    let key_pair = KeyPair::generate().unwrap();
    let cert = match issuer {
        Some((ca, ca_key)) => params.signed_by(&key_pair, ca, ca_key).unwrap(),
        None => params.self_signed(&key_pair).unwrap(),
    };
    (cert, key_pair)
}

fn identity_pem(cert: &Certificate, key: &KeyPair) -> Vec<u8> {
    format!("{}{}", cert.pem(), key.serialize_pem()).into_bytes()
}

fn write_pem(path: &Path, contents: &str) -> String {
    std::fs::write(path, contents).unwrap();
    path.to_string_lossy().into_owned()
}

fn generate_pki() -> TestPki {
    let dir = tempfile::tempdir().unwrap();
    let (ca_cert, ca_key) = new_ca("rustycog-test-client-ca");
    let (foreign_ca, foreign_ca_key) = new_ca("rustycog-foreign-client-ca");
    let (server_cert, server_key) = new_end_entity(
        vec!["127.0.0.1".into(), "localhost".into()],
        "rustycog-test-server",
        ExtendedKeyUsagePurpose::ServerAuth,
        Some((&ca_cert, &ca_key)),
    );
    let (client_cert, client_key) = new_end_entity(
        vec!["mtls-client.test".into()],
        "mtls-client",
        ExtendedKeyUsagePurpose::ClientAuth,
        Some((&ca_cert, &ca_key)),
    );
    let (foreign_cert, foreign_key) = new_end_entity(
        vec!["foreign-client.test".into()],
        "foreign-client",
        ExtendedKeyUsagePurpose::ClientAuth,
        Some((&foreign_ca, &foreign_ca_key)),
    );

    let server_cert_path = write_pem(&dir.path().join("server.crt"), &server_cert.pem());
    let server_key_path = write_pem(&dir.path().join("server.key"), &server_key.serialize_pem());
    let client_ca_path = write_pem(&dir.path().join("client-ca.crt"), &ca_cert.pem());

    TestPki {
        client_cert_path: write_pem(&dir.path().join("client.crt"), &client_cert.pem()),
        client_key_path: write_pem(&dir.path().join("client.key"), &client_key.serialize_pem()),
        server_cert_path,
        server_key_path,
        client_ca_path,
        client_identity_pem: identity_pem(&client_cert, &client_key),
        client_der: client_cert.der().as_ref().to_vec(),
        foreign_identity_pem: identity_pem(&foreign_cert, &foreign_key),
        _dir: dir,
    }
}

fn ephemeral_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// serve_router selects TLS-only when the ports are equal. Keep both
// reservations alive during fixture preparation, until just before bind.
fn reserve_dual_bind(pki: &TestPki) -> (ServerConfig, [TcpListener; 2]) {
    let listeners = std::array::from_fn(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let [http, tls] = listeners
        .each_ref()
        .map(|socket| socket.local_addr().unwrap().port());
    let config = dual_bind_config(pki, http, tls, pki.client_ca_path.clone());
    (config, listeners)
}

fn app_state() -> AppState {
    let command_service = Arc::new(GenericCommandService::new(Arc::new(
        CommandRegistry::default(),
    )));
    let extractor =
        UserIdExtractor::from_resolved_secret("rustycog-test-hs256-secret").expect("jwt");
    let checker: Arc<dyn PermissionChecker> = Arc::new(InMemoryPermissionChecker::new());
    AppState::new(command_service, extractor, checker)
}

fn dual_bind_config(
    pki: &TestPki,
    cleartext_port: u16,
    tls_listen: u16,
    tls_client_ca_path: String,
) -> ServerConfig {
    ServerConfig {
        host: "127.0.0.1".into(),
        port: cleartext_port,
        tls_enabled: true,
        tls_cert_path: pki.server_cert_path.clone(),
        tls_key_path: pki.server_key_path.clone(),
        tls_client_ca_path,
        tls_require_client_cert: false,
        tls_port: tls_listen,
    }
}

fn https_client(identity_pem: Option<&[u8]>) -> reqwest::Client {
    // Workspace reqwest still enables default-tls; rustycog tests disable it.
    // Force rustls so PEM client identities are not applied via native-tls.
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .timeout(Duration::from_secs(5));
    if let Some(pem) = identity_pem {
        builder = builder.identity(reqwest::Identity::from_pem(pem).unwrap());
    }
    builder.build().unwrap()
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

fn spawn_server(config: ServerConfig) -> tokio::task::JoinHandle<anyhow::Result<()>> {
    let router = create_prefixed_router(app_state(), Arc::new(ReadinessProbe::new("hive")));
    tokio::spawn(async move { serve_router(router, config).await })
}

async fn wait_until_ready(
    handle: &tokio::task::JoinHandle<anyhow::Result<()>>,
    client: &reqwest::Client,
    url: &str,
) {
    let start = Instant::now();
    loop {
        assert!(
            !handle.is_finished(),
            "TLS server exited before becoming ready"
        );
        match client.get(url).send().await {
            Ok(_) => return,
            Err(err) => {
                assert!(
                    start.elapsed() <= Duration::from_secs(5),
                    "TLS server not ready after 5s: {err}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn wait_dual_bind_ready(
    handle: &tokio::task::JoinHandle<anyhow::Result<()>>,
    pki: &TestPki,
    cleartext_port: u16,
    tls_port: u16,
) {
    let cleartext = format!("http://127.0.0.1:{cleartext_port}/health");
    let tls_health = format!("https://127.0.0.1:{tls_port}/health");
    wait_until_ready(handle, &http_client(), &cleartext).await;
    wait_until_ready(
        handle,
        &https_client(Some(&pki.client_identity_pem)),
        &tls_health,
    )
    .await;
}

async fn assert_2xx(client: &reqwest::Client, url: &str) {
    let response = client.get(url).send().await.unwrap();
    assert!(
        response.status().is_success(),
        "expected 2xx, got {}",
        response.status()
    );
}

#[tokio::test]
async fn dual_bind_http_and_optional_mtls() {
    install_crypto();
    let pki = generate_pki();
    let (config, reservations) = reserve_dual_bind(&pki);
    let health = format!("{SERVICE_PREFIX}/health");
    let cleartext_url = format!("http://127.0.0.1:{}{health}", config.port);
    let tls_url = format!("https://127.0.0.1:{}{health}", config.tls_port);
    drop(reservations);
    let handle = spawn_server(config);

    let plain = http_client();
    wait_until_ready(&handle, &plain, &cleartext_url).await;
    let tls_probe = https_client(None);
    wait_until_ready(&handle, &tls_probe, &tls_url).await;

    assert_2xx(&plain, &cleartext_url).await;
    assert_2xx(&tls_probe, &tls_url).await;

    let mesh = https_client(Some(&pki.client_identity_pem));
    assert_2xx(&mesh, &tls_url).await;

    let foreign = https_client(Some(&pki.foreign_identity_pem));
    match foreign.get(&tls_url).send().await {
        Err(_) => {}
        Ok(response) => assert!(
            !response.status().is_success(),
            "foreign client cert must not get 2xx, got {}",
            response.status()
        ),
    }

    handle.abort();
}

fn administration_client_config(
    pki: &TestPki,
    server: &ServerConfig,
) -> hive_configuration::AppConfig {
    let mut config = hive_configuration::AppConfig::default();
    config.iam_service.api_key = uuid::Uuid::new_v4().simple().to_string();
    config.server.clone_from(server);
    config
        .server
        .tls_cert_path
        .clone_from(&pki.client_cert_path);
    config.server.tls_key_path.clone_from(&pki.client_key_path);
    config
}

#[tokio::test]
async fn administration_transport_preserves_issuer_and_never_redirects_credentials() {
    use axum::{
        http::{HeaderMap, StatusCode},
        response::{IntoResponse, Redirect},
        routing::post,
        Extension, Json, Router,
    };
    use hive_domain::port::work_connection::{
        Fact, IamWorkConnectionClient, WorkError, WorkReply, WorkRequest,
    };
    use hive_infra::iam::work_connection::HttpWorkConnectionClient;
    use rustycog::{http::PeerClientCertificate, permission::PrincipalRef};
    use serde_json::{json, Value};

    install_crypto();
    let pki = generate_pki();
    let (mut server, reservations) = reserve_dual_bind(&pki);
    let tls_port = server.tls_port;
    server.tls_require_client_cert = true;
    let mut config = administration_client_config(&pki, &server);
    assert!(
        HttpWorkConnectionClient::from_config(&config).is_err(),
        "HTTP is not a workload transport"
    );
    config.iam_service.base_url = format!("https://127.0.0.1:{tls_port}");
    let organization = uuid::Uuid::new_v4();
    let connection = uuid::Uuid::new_v4();
    let operation = uuid::Uuid::new_v4();
    let correlation = uuid::Uuid::new_v4();
    let actor =
        PrincipalRef::new("https://platform.example.invalid/iam", uuid::Uuid::new_v4()).unwrap();
    let expected = json!({
        "actor":{"issuer":actor.issuer,"subject":actor.subject}, "correlation_id":correlation,
        "request":{"kind":"test","operation_id":operation,"connection_id":connection,
                   "revision":1,"expected_version":3}
    });
    let token = config.iam_service.api_key.clone();
    let rpc = format!("/iam/internal/organizations/{organization}/work-connections/v1");
    let peer = Router::new()
        .route("/health", axum::routing::get(|| async { "ready" }))
        .route(
            "/unexpected",
            axum::routing::any(|| async { StatusCode::CONFLICT }),
        )
        .route(
            &rpc,
            post(
                move |Extension(_cert): Extension<PeerClientCertificate>,
                      headers: HeaderMap,
                      Json(body): Json<Value>| async move {
                    if headers.contains_key("authorization")
                        || headers.contains_key("cookie")
                        || headers.contains_key("x-iam-internal-token")
                    {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    if body["request"]["kind"] == "list" {
                        return Redirect::temporary("/unexpected").into_response();
                    }
                    if body != expected {
                        return StatusCode::BAD_REQUEST.into_response();
                    }
                    Json(
                        json!({"connection_id":connection,"operation_id":operation,"generation":0,
                "version":4,"revision":1,"at":5,"fact":"test_started",
                "test_id":uuid::Uuid::new_v4(),"expires_at":605}),
                    )
                    .into_response()
                },
            ),
        );
    let http_port = server.port;
    drop(reservations);
    let handle = tokio::spawn(async move { serve_router(peer, server).await });
    wait_dual_bind_ready(&handle, &pki, http_port, tls_port).await;
    let client = HttpWorkConnectionClient::from_config(&config).unwrap();
    let request = WorkRequest::Test {
        operation_id: operation,
        connection_id: connection,
        expected_version: 3,
        revision: 1,
    };
    let reply = client
        .dispatch(organization, &actor, correlation, &request)
        .await;
    let redirect = client
        .dispatch(organization, &actor, correlation, &WorkRequest::List)
        .await;
    handle.abort();
    let _ = handle.await;
    assert!(
        matches!(reply, Ok(WorkReply::Receipt(result)) if result.connection_id == connection
        && result.operation_id == operation && result.version == 4 && matches!(result.fact, Fact::TestStarted { .. }))
    );
    assert!(
        matches!(redirect, Err(WorkError::Unavailable)),
        "a followed redirect would return a conflict"
    );
}
#[path = "https_mesh_optional_mtls/directory_enrollment.rs"]
mod directory_enrollment;
#[path = "https_mesh_optional_mtls/directory_transports.rs"]
mod directory_transports;
