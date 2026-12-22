use super::{
    admitted, hive_routes, manifesto_routes, origin, pem, projection_client, reader_client,
    DnsSanPeerVerifier, Endpoint, PeerVerifier, Role, READ,
};
use crate::{
    Audience, Binding, Cursor, Delta, Entry, Error, Feed, Grant, Head, Level, Notice,
    OrganizationEvidence, OrganizationProof, Page, Phase, Position, Principal, Projection,
    Question, Root, Target, Writer,
};
use async_trait::async_trait;
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustycog::http::PeerClientCertificate;
use rustycog::permission::{Permission, PrincipalPolicy};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct TestVerifier;

impl PeerVerifier for TestVerifier {
    fn identify(&self, peer: &PeerClientCertificate) -> Option<Role> {
        match peer.der.as_slice() {
            [1] => Some(Role::Sentinel),
            [2] => Some(Role::Manifesto),
            _ => None,
        }
    }
}

struct StubBackend {
    stream: Uuid,
    fail: AtomicBool,
}

impl StubBackend {
    fn new() -> Self {
        Self {
            stream: Uuid::from_u128(0xAA),
            fail: AtomicBool::new(false),
        }
    }

    fn sample_entry(&self, root: Root, generation: i64) -> Entry {
        let principal = Principal {
            issuer: "https://platform.example/iam".into(),
            subject: Uuid::from_u128(7),
        };
        let (audience, grant) = match root {
            Root::Organization(_) => (
                Audience::Principal(principal.clone()),
                Grant::Organization {
                    principal,
                    level: Level::Read,
                },
            ),
            Root::Project(_) => (
                Audience::Account(Uuid::from_u128(7)),
                Grant::Project {
                    account: Uuid::from_u128(7),
                    level: Level::Read,
                },
            ),
        };
        Entry {
            position: Position {
                stream: self.stream,
                root,
                generation,
                mutation: Uuid::from_u128(0xBB),
            },
            audience,
            events: vec![Uuid::from_u128(0xCC)],
            delta: Delta {
                removed: vec![],
                added: vec![grant],
            },
        }
    }
}

#[async_trait]
impl Projection for StubBackend {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        Ok(self.sample_entry(root, generation))
    }

    async fn acknowledge(&self, _position: Position) -> Result<(), Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    async fn pending(&self, _after: Option<Uuid>) -> Result<Vec<Position>, Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        Ok(vec![
            self.sample_entry(Root::Organization(Uuid::from_u128(9)), 1)
                .position,
        ])
    }
}

#[async_trait]
impl Feed for StubBackend {
    async fn heartbeat(&self) -> Result<Cursor, Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        Ok(Cursor {
            stream: self.stream,
            offset: 1,
        })
    }

    async fn replay(&self, after: Cursor) -> Result<Page, Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        let entry = self.sample_entry(Root::Organization(Uuid::from_u128(9)), 1);
        Ok(Page {
            through: Cursor {
                stream: after.stream,
                offset: after.offset + 1,
            },
            notices: vec![Notice {
                cursor: after.offset + 1,
                position: entry.position,
                audience: entry.audience,
                phase: Phase::Committed,
            }],
        })
    }
}

#[async_trait]
impl OrganizationProof for StubBackend {
    async fn prove(&self, question: Question) -> Result<OrganizationEvidence, Error> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        Ok(OrganizationEvidence {
            question,
            stream: self.stream,
            resource: Head {
                committed: 2,
                projected: 2,
            },
            principal: Some(Head {
                committed: 2,
                projected: 1,
            }),
            level: Some(Level::Admin),
        })
    }
}

fn binding() -> Binding {
    Binding {
        store_id: "store-test".into(),
        model_id: Some("model-1".into()),
        principal: PrincipalPolicy::new("https://platform.example/iam", false).unwrap(),
    }
}

fn request(peer: Option<u8>) -> Request {
    let mut request = Request::builder()
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    if let Some(byte) = peer {
        request
            .extensions_mut()
            .insert(PeerClientCertificate { der: vec![byte] });
    }
    request
}

fn leaf_cert(
    sans: Vec<String>,
    lifetime_secs: u64,
    ca: &rcgen::Certificate,
    ca_key: &KeyPair,
) -> (Vec<u8>, String) {
    let mut params = CertificateParams::new(sans).unwrap();
    let start = std::time::SystemTime::now() - Duration::from_secs(60);
    params.not_before = start.into();
    params.not_after = (start + Duration::from_secs(lifetime_secs)).into();
    params.use_authority_key_identifier_extension = true;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ClientAuth,
        ExtendedKeyUsagePurpose::ServerAuth,
    ];
    let key = KeyPair::generate().unwrap();
    let cert = params.signed_by(&key, ca, ca_key).unwrap();
    let combined = format!("{}{}", cert.pem(), key.serialize_pem());
    (cert.der().to_vec(), combined)
}

#[test]
fn replay_identity_cannot_acknowledge_and_projection_identity_cannot_read_proofs() {
    let sentinel = request(Some(1));
    let reader = request(Some(2));
    assert!(admitted(&sentinel, &TestVerifier, Role::Sentinel));
    assert!(admitted(&reader, &TestVerifier, Role::Manifesto));
    assert!(!admitted(&reader, &TestVerifier, Role::Sentinel));
    assert!(!admitted(&sentinel, &TestVerifier, Role::Manifesto));
    for peer in [None, Some(3)] {
        assert!(!admitted(&request(peer), &TestVerifier, Role::Sentinel));
    }
}

#[test]
fn user_and_forwarded_credentials_never_supply_workload_authority() {
    for hdr in [
        "cookie",
        "authorization",
        "origin",
        "x-principal-sub",
        "x-principal-iss",
    ] {
        let mut incoming = request(Some(1));
        incoming
            .headers_mut()
            .insert(hdr, "synthetic".parse().unwrap());
        assert!(!admitted(&incoming, &TestVerifier, Role::Sentinel));
    }
}

#[test]
fn origins_are_private_https_origins_only() {
    for invalid in [
        "http://hive.example",
        "https://a@hive.example",
        "https://hive.example/private",
        "https://hive.example/?next=other",
        "https://hive.example/#project",
        "https://127.0.0.1",
    ] {
        assert!(origin(invalid).is_err());
    }
    assert!(origin("https://hive.example:9443").is_ok());
}

#[test]
fn dns_san_verifier_enforces_exact_disjoint_short_lived_identities() {
    assert!(DnsSanPeerVerifier::new("envoy-mesh".into(), None, &[]).is_err());
    assert!(DnsSanPeerVerifier::new("bad san".into(), None, &[]).is_err());
    assert!(DnsSanPeerVerifier::new("sentinel.local".into(), None, &["sentinel.local"]).is_err());
    assert!(DnsSanPeerVerifier::new("same.local".into(), Some("SAME.local".into()), &[]).is_err());
    assert!(
        DnsSanPeerVerifier::new("sentinel.local".into(), Some("envoy-mesh".into()), &[]).is_err()
    );

    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();

    let verifier = DnsSanPeerVerifier::new(
        "sentinel.svc.local".into(),
        Some("manifesto.svc.local".into()),
        &["gateway.svc.local"],
    )
    .unwrap();

    let (sentinel_der, _) = leaf_cert(vec!["sentinel.svc.local".into()], 1800, &ca, &ca_key);
    let (manifesto_der, _) = leaf_cert(vec!["MANIFESTO.svc.local".into()], 1800, &ca, &ca_key);
    let (multi_der, _) = leaf_cert(
        vec!["sentinel.svc.local".into(), "extra.local".into()],
        1800,
        &ca,
        &ca_key,
    );
    let (long_der, _) = leaf_cert(vec!["sentinel.svc.local".into()], 7200, &ca, &ca_key);
    let (other_der, _) = leaf_cert(vec!["other.svc.local".into()], 1800, &ca, &ca_key);

    assert_eq!(
        verifier.identify(&PeerClientCertificate { der: sentinel_der }),
        Some(Role::Sentinel)
    );
    assert_eq!(
        verifier.identify(&PeerClientCertificate { der: manifesto_der }),
        Some(Role::Manifesto)
    );
    for bad in [
        vec![],
        vec![0u8; 16_385],
        b"not-der".to_vec(),
        multi_der,
        long_der,
        other_der,
    ] {
        assert_eq!(verifier.identify(&PeerClientCertificate { der: bad }), None);
    }
}

#[tokio::test]
async fn routes_reject_bad_binding_nil_id_and_backend_failures() {
    let backend = Arc::new(StubBackend::new());
    let mut bad_binding = binding();
    bad_binding.store_id.clear();
    assert!(hive_routes(
        bad_binding.clone(),
        Arc::new(TestVerifier),
        backend.clone(),
        backend.clone(),
        backend.clone(),
    )
    .is_err());
    assert!(manifesto_routes(bad_binding, Arc::new(TestVerifier), backend.clone()).is_err());

    let router = hive_routes(
        binding(),
        Arc::new(TestVerifier),
        backend.clone(),
        backend.clone(),
        backend.clone(),
    )
    .unwrap();
    let send = |path: &str, peer: u8, body: serde_json::Value| {
        let mut req = axum::http::Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut()
            .insert(PeerClientCertificate { der: vec![peer] });
        router.clone().oneshot(req)
    };
    let bad_id =
        serde_json::json!({"id": Uuid::nil(), "binding": binding(), "payload": "heartbeat"});
    assert_eq!(
        send(READ, 2, bad_id).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let mut wrong_b = binding();
    wrong_b.store_id = "other".into();
    let wrong_env =
        serde_json::json!({"id": Uuid::new_v4(), "binding": wrong_b, "payload": "heartbeat"});
    assert_eq!(
        send(READ, 2, wrong_env).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(READ, 2, serde_json::json!({"bad": true}))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    backend.fail.store(true, Ordering::Relaxed);
    let ok_env =
        serde_json::json!({"id": Uuid::new_v4(), "binding": binding(), "payload": "heartbeat"});
    assert_eq!(
        send(READ, 2, ok_env).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

struct MtlsFixture {
    dir: TempDir,
    server: rustycog::http::OwnedHttpServer,
    backend: Arc<StubBackend>,
    sentinel: Endpoint,
    manifesto: Endpoint,
}

async fn start_mtls_fixture() -> MtlsFixture {
    let dir = TempDir::new().unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let ca_path = dir.path().join("ca.crt");
    std::fs::write(&ca_path, ca.pem()).unwrap();

    let server_key = KeyPair::generate().unwrap();
    let mut server_params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server_cert = server_params.signed_by(&server_key, &ca, &ca_key).unwrap();
    let srv_crt = dir.path().join("server.crt");
    let srv_key = dir.path().join("server.key");
    std::fs::write(&srv_crt, server_cert.pem()).unwrap();
    std::fs::write(&srv_key, server_key.serialize_pem()).unwrap();

    let (_, sentinel_pem) = leaf_cert(vec!["sentinel.local".into()], 1800, &ca, &ca_key);
    let (_, manifesto_pem) = leaf_cert(vec!["manifesto.local".into()], 1800, &ca, &ca_key);
    let sentinel_path = dir.path().join("sentinel.pem");
    let manifesto_path = dir.path().join("manifesto.pem");
    std::fs::write(&sentinel_path, sentinel_pem).unwrap();
    std::fs::write(&manifesto_path, manifesto_pem).unwrap();

    let verifier = Arc::new(
        DnsSanPeerVerifier::new("sentinel.local".into(), Some("manifesto.local".into()), &[])
            .unwrap(),
    );
    let backend = Arc::new(StubBackend::new());
    let app = hive_routes(
        binding(),
        verifier.clone(),
        backend.clone(),
        backend.clone(),
        backend.clone(),
    )
    .unwrap()
    .merge(manifesto_routes(binding(), verifier, backend.clone()).unwrap());
    let cfg = rustycog::config::ServerConfig {
        host: "127.0.0.1".into(),
        port: 0,
        tls_enabled: true,
        tls_port: 0,
        tls_require_client_cert: true,
        tls_cert_path: srv_crt.to_string_lossy().into_owned(),
        tls_key_path: srv_key.to_string_lossy().into_owned(),
        tls_client_ca_path: ca_path.to_string_lossy().into_owned(),
    };
    let server = rustycog::http::start_router_owned(app, cfg).await.unwrap();
    let origin = format!("https://localhost:{}", server.local_addrs()[0].port());
    let ca_str = ca_path.to_string_lossy().into_owned();
    MtlsFixture {
        dir,
        server,
        backend,
        sentinel: Endpoint {
            origin: origin.clone(),
            ca_file: ca_str.clone(),
            identity_file: sentinel_path.to_string_lossy().into_owned(),
        },
        manifesto: Endpoint {
            origin,
            ca_file: ca_str,
            identity_file: manifesto_path.to_string_lossy().into_owned(),
        },
    }
}

#[tokio::test]
async fn mtls_clients_and_routes_roundtrip_projection_feed_and_proof() {
    let mut fx = start_mtls_fixture().await;
    let hive_proj = projection_client(&fx.sentinel, Writer::Hive, binding()).unwrap();
    let man_proj = projection_client(&fx.sentinel, Writer::Manifesto, binding()).unwrap();
    let (feed, proof) = reader_client(&fx.manifesto, binding()).unwrap();

    let pending = hive_proj.pending(None).await.unwrap();
    assert_eq!(pending.len(), 1);
    let entry = hive_proj.entry(pending[0].root, 1).await.unwrap();
    assert_eq!(entry.position, pending[0]);
    hive_proj.acknowledge(entry.position).await.unwrap();

    let proj_entry = man_proj
        .entry(Root::Project(Uuid::from_u128(42)), 1)
        .await
        .unwrap();
    man_proj.acknowledge(proj_entry.position).await.unwrap();

    let head = feed.heartbeat().await.unwrap();
    assert_eq!(head.stream, fx.backend.stream);
    let page = feed
        .replay(Cursor {
            stream: head.stream,
            offset: 0,
        })
        .await
        .unwrap();
    assert_eq!(page.notices.len(), 1);

    let question = Question {
        target: Target::Organization(Uuid::from_u128(9)),
        action: Permission::Admin,
        organization: Uuid::from_u128(9),
        principal: Some(Principal {
            issuer: "https://platform.example/iam".into(),
            subject: Uuid::from_u128(7),
        }),
    };
    let evidence = proof.prove(question.clone()).await.unwrap();
    assert_eq!(evidence.question, question);
    assert_eq!(evidence.level, Some(Level::Admin));

    let wrong_proj = projection_client(&fx.manifesto, Writer::Hive, binding()).unwrap();
    assert_eq!(wrong_proj.pending(None).await, Err(Error::Unavailable));
    let (wrong_feed, _) = reader_client(&fx.sentinel, binding()).unwrap();
    assert_eq!(wrong_feed.heartbeat().await, Err(Error::Unavailable));

    assert!(pem(fx.dir.path().to_str().unwrap()).is_err());
    let empty = fx.dir.path().join("empty.pem");
    std::fs::write(&empty, b"").unwrap();
    assert!(pem(empty.to_str().unwrap()).is_err());
    assert!(projection_client(
        &Endpoint {
            origin: "https://localhost:443".into(),
            ca_file: empty.to_string_lossy().into_owned(),
            identity_file: fx.sentinel.identity_file.clone(),
        },
        Writer::Hive,
        binding(),
    )
    .is_err());

    let now = tokio::time::Instant::now();
    let budget = rustycog::http::HttpShutdownBudget::new(
        now + Duration::from_secs(1),
        now + Duration::from_secs(2),
    )
    .unwrap();
    fx.server.request_shutdown(budget);
    let _ = fx.server.wait_for_server_exit().await;
}
