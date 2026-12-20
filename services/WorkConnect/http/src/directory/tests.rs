//! The extension represents the TLS listener's verified leaf. No forwarded
//! certificate header substitutes for it. The real registry dispatches once.
use super::{router, Peer, TOKEN};
use async_trait::async_trait;
use axum::{
    http::{header, StatusCode},
    Extension,
};
use axum_test::TestServer;
use rustycog::{
    command::GenericCommandService, config::CommandConfig, http::PeerClientCertificate,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use uuid::Uuid;
use work_connect_application::command::{CommandRegistryFactory, DirectoryControl};
use work_connect_domain::{
    digest,
    provisioning::{
        administration::{DirectoryOperations, Reply, Request},
        Binding, ConfigRevision, Epoch, Issue, Reason, Scope, SourceKind,
    },
};

const PATH: &str = "/internal/directory/v1/control";
const LEAF: &[u8] = b"fixture verified client leaf";

#[derive(Default)]
struct Controller(AtomicUsize);

#[async_trait]
impl DirectoryOperations for Controller {
    async fn execute(&self, input: Request) -> Result<Reply, Reason> {
        self.0.fetch_add(1, Ordering::SeqCst);
        match input.profile.as_u128() {
            1 => Err(Reason::Denied),
            2 => Err(Reason::Stale),
            3 => Err(Reason::Invalid(Issue::Missing)),
            4 => Err(Reason::Incomplete(Issue::Pages)),
            5 => Err(Reason::Unavailable),
            _ => Ok(Reply {
                binding: Binding {
                    scope: Scope {
                        organization: input.organization,
                        population: input.population,
                        source: input.profile,
                    },
                    enabled: true,
                    kind: SourceKind::Scim,
                    fingerprint: [4; 32],
                    epoch: Epoch(1),
                    config: ConfigRevision(1),
                },
                connection: None,
                login_issuer: None,
                enrollment: None,
                cursor: 1,
                revision: 1,
                report: None,
                state: "complete".into(),
                groups: vec![],
                person: None,
                preview: None,
                permit: None,
                applied: None,
            }),
        }
    }
}

fn server(controller: &Arc<Controller>, token: &str, leaf: Option<&[u8]>) -> TestServer {
    let (registry, _) = CommandRegistryFactory::create_work_connect_registry(
        BTreeMap::new(),
        None,
        Some(controller.clone()),
        &CommandConfig::default(),
    );
    let control = DirectoryControl::new(Arc::new(GenericCommandService::new(Arc::new(registry))));
    let pin = Sha256::digest(LEAF).into();
    let mut routes = router(control, Arc::new(Peer::new(pin, token).unwrap()));
    if let Some(der) = leaf {
        routes = routes.layer(Extension(PeerClientCertificate { der: der.to_vec() }));
    }
    TestServer::new(routes).unwrap()
}

fn report(profile: u128) -> Value {
    json!({"organization":Uuid::from_u128(77),"population":Uuid::from_u128(78),
           "profile":Uuid::from_u128(profile),"action":{"action":"report"}})
}

#[tokio::test]
async fn scoped_control_needs_both_peer_proofs_without_browser_authority() {
    let token = digest(&Uuid::new_v4().to_string());
    assert!(Peer::new([0; 32], &token).is_none());
    assert!(Peer::new([1; 32], "invalid").is_none());
    let controller = Arc::new(Controller::default());
    for leaf in [None, Some(&[][..]), Some(&b"unrelated"[..])] {
        let endpoint = server(&controller, &token, leaf);
        let response = endpoint
            .post(PATH)
            .add_header(TOKEN, &token)
            .add_header("x-forwarded-client-cert", "untrusted")
            .json(&report(9))
            .await;
        assert_eq!(response.status_code(), StatusCode::FORBIDDEN);
    }
    let endpoint = server(&controller, &token, Some(LEAF));
    for (name, value) in [
        ("cookie", "session=unrelated"),
        ("origin", "https://example.invalid"),
        ("authorization", "unrelated"),
        (TOKEN, "duplicate"),
    ] {
        let response = endpoint
            .post(PATH)
            .add_header(TOKEN, &token)
            .add_header(name, value)
            .json(&report(9))
            .await;
        assert_eq!(response.status_code(), StatusCode::FORBIDDEN);
    }
    for other in ["unparseable".to_owned(), digest("wrong fixture")] {
        let response = endpoint
            .post(PATH)
            .add_header(TOKEN, other)
            .json(&report(9))
            .await;
        assert_eq!(response.status_code(), StatusCode::FORBIDDEN);
    }
    assert_eq!(controller.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn real_command_path_preserves_refusal_status_and_stable_scope() {
    let token = digest(&Uuid::new_v4().to_string());
    let controller = Arc::new(Controller::default());
    let endpoint = server(&controller, &token, Some(LEAF));
    let query = format!("{PATH}?override=1");
    for (path, body) in [
        (query.as_str(), report(9)),
        (PATH, json!({})),
        (PATH, json!("x".repeat(4097))),
    ] {
        let response = endpoint
            .post(path)
            .add_header(TOKEN, &token)
            .json(&body)
            .await;
        assert_eq!(response.status_code(), StatusCode::BAD_REQUEST);
    }
    for (profile, status) in [
        (0, 503),
        (1, 403),
        (2, 409),
        (3, 400),
        (4, 503),
        (5, 503),
        (9, 200),
    ] {
        let response = endpoint
            .post(PATH)
            .add_header(TOKEN, &token)
            .json(&report(profile))
            .await;
        assert_eq!(response.status_code().as_u16(), status);
        assert_eq!(response.header(header::CACHE_CONTROL), "no-store");
        if status == 200 {
            let body = response.json::<Value>();
            assert_eq!(body["binding"]["scope"]["source"], report(9)["profile"]);
            assert_eq!(
                body["binding"]["scope"]["organization"],
                report(9)["organization"]
            );
        }
    }
    assert_eq!(controller.0.load(Ordering::SeqCst), 6);
}
