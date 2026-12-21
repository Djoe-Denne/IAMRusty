//! A scripted, mutually authenticated Hive listener observes the principal
//! and the organization resolved from the real project writer.
use super::{
    platform_subject, project_resource, seed_org_project, setup_test_server, PLATFORM_ISSUER,
};
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Extension, Json, Router,
};
use manifesto_domain::{MaterialPart, MaterialPurpose, ProjectCustody, ProjectScope};
use manifesto_infra::directory::{HttpOrganizationDirectory, ProjectDirectoryChecker};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustycog::{
    config::ServerConfig,
    http::{start_router_owned, HttpShutdownBudget, PeerClientCertificate},
    permission::{
        InMemoryPermissionChecker, Permission, PermissionChecker, PrincipalRef, ResourceRef,
        Subject,
    },
};
use serde_json::{json, Value};
use serial_test::serial;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::time::Instant;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn writer_separates_missing_personal_and_organization_projects_without_directory() {
    use super::fixtures::DbFixtures;
    use manifesto_application::organization_budget::{Operation, Refusal, Scope};
    use manifesto_infra::organization_budget::Client;

    let (fixture, _, _, _, _) = Box::pin(setup_test_server()).await.unwrap();
    let db = fixture.db();
    let author = Uuid::new_v4();
    let personal = DbFixtures::project()
        .personal(author)
        .commit(db.clone())
        .await
        .unwrap()
        .id();
    let org = Uuid::new_v4();
    let records = super::custody::Records::default();
    let a = seed_org_project(db.clone(), &records, org, author, "private", "Budget A").await;
    let b = seed_org_project(db.clone(), &records, org, author, "private", "Budget B").await;
    let client = Client::fixture(1, 1);
    let one = client.clone().bind(db.clone());
    let two = client.bind(db);
    assert_eq!(
        one.charge(Scope::Project(Uuid::new_v4()), Operation::Read)
            .await,
        Err(Refusal::Missing)
    );
    for replica in [&one, &two] {
        replica
            .charge(Scope::Project(personal), Operation::Read)
            .await
            .unwrap();
    }
    one.charge(Scope::Project(a), Operation::Read)
        .await
        .unwrap();
    assert!(matches!(
        two.charge(Scope::Project(b), Operation::Read).await,
        Err(Refusal::Exhausted(1..=60))
    ));
    two.charge(Scope::Organization(org), Operation::Write)
        .await
        .unwrap();
    assert!(matches!(
        one.charge(Scope::Project(a), Operation::Write).await,
        Err(Refusal::Exhausted(1..=60))
    ));
}

#[tokio::test]
#[serial]
async fn project_pages_count_independent_and_mapped_reasons_only_after_current_owner_admission() {
    use super::fixtures::DbFixtures;
    use manifesto_domain::{ProjectListFilters, ProjectReadRepository, ProjectReadScope};
    use manifesto_infra::repository::ProjectReadRepositoryImpl;
    use std::collections::BTreeSet;

    let (fixture, _, _, _, _) = Box::pin(setup_test_server()).await.unwrap();
    let db = fixture.db();
    let repository = ProjectReadRepositoryImpl::new(db.clone());
    let [a, b, withdrawn, viewer, creator] = std::array::from_fn(|_| Uuid::new_v4());
    let records = super::custody::Records::default();
    let mapped =
        seed_org_project(db.clone(), &records, a, creator, "private", "Scope mapped").await;
    let direct =
        seed_org_project(db.clone(), &records, b, creator, "private", "Scope direct").await;
    let foreign =
        seed_org_project(db.clone(), &records, b, creator, "private", "Scope foreign").await;
    let blocked = seed_org_project(
        db.clone(),
        &records,
        withdrawn,
        creator,
        "private",
        "Scope blocked",
    )
    .await;
    for id in [direct, blocked] {
        DbFixtures::member()
            .direct(id, viewer, creator)
            .commit(db.clone())
            .await
            .unwrap();
    }
    let suspended_id = Uuid::new_v4();
    let suspended = DbFixtures::project()
        .id(suspended_id)
        .organization(a, creator)
        .status("suspended")
        .protected(records.seed(a, suspended_id, "Scope suspended"))
        .commit(db.clone())
        .await
        .unwrap()
        .id();
    let mut filters = ProjectListFilters {
        viewer_user_id: Some(viewer),
        org_admin_ids: vec![withdrawn],
        page_size: 1,
        ..Default::default()
    };
    let owners = repository
        .organization_owners(&filters, None)
        .await
        .unwrap();
    let expected = BTreeSet::from([a, b, withdrawn]);
    assert_eq!(owners, expected.iter().copied().collect::<Vec<_>>());
    assert_eq!(
        repository
            .organization_owners(&filters, Some(owners[0]))
            .await
            .unwrap(),
        owners[1..]
    );
    filters.directory = Some(Arc::new(ProjectReadScope::from([
        (a, BTreeSet::from([mapped, foreign, suspended])),
        (b, BTreeSet::new()),
    ])));
    assert_eq!(
        repository
            .count_with_filters(filters.clone())
            .await
            .unwrap(),
        2
    );
    let mut ids = BTreeSet::new();
    for page in 0..2 {
        filters.page = page;
        let rows = repository.list_with_filters(filters.clone()).await.unwrap();
        assert_eq!(rows.len(), 1);
        ids.insert(rows[0].id);
    }
    assert_eq!(ids, BTreeSet::from([mapped, direct]));
    filters.page = 2;
    assert!(repository
        .list_with_filters(filters.clone())
        .await
        .unwrap()
        .is_empty());
    filters.directory = Some(Arc::default());
    assert_eq!(repository.count_with_filters(filters).await.unwrap(), 0);
}

struct Certificates {
    server: ServerConfig,
    identity: String,
    leaf: Vec<u8>,
    credential: String,
}

fn files(root: &Path, token: &str) -> Certificates {
    let write = |name: &str, data: &str| {
        let path = root.join(name);
        std::fs::write(&path, data).unwrap();
        path.to_string_lossy().into_owned()
    };
    let mut issuer = CertificateParams::new(Vec::new()).unwrap();
    issuer.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    issuer.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let key = KeyPair::generate().unwrap();
    let ca = issuer.self_signed(&key).unwrap();
    let leaf = |name: &str, role| {
        let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        params.extended_key_usages = vec![role];
        let private = KeyPair::generate().unwrap();
        (params.signed_by(&private, &ca, &key).unwrap(), private)
    };
    let (server, server_key) = leaf("127.0.0.1", ExtendedKeyUsagePurpose::ServerAuth);
    let (client, private) = leaf("manifesto.test", ExtendedKeyUsagePurpose::ClientAuth);
    Certificates {
        server: ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: true,
            tls_port: 0,
            tls_cert_path: write("server.crt", &server.pem()),
            tls_key_path: write("server.key", &server_key.serialize_pem()),
            tls_client_ca_path: write("ca.crt", &ca.pem()),
            tls_require_client_cert: true,
        },
        identity: write(
            "client.pem",
            &format!("{}{}", client.pem(), private.serialize_pem()),
        ),
        leaf: client.der().as_ref().to_vec(),
        credential: write("decision", token),
    }
}

struct Expected {
    leaf: Vec<u8>,
    credential: String,
    org: Uuid,
    project: Uuid,
    user: Uuid,
    mode: AtomicU8,
}

impl Expected {
    fn answer(
        &self,
        certificate: &PeerClientCertificate,
        headers: &HeaderMap,
        input: &Value,
    ) -> Response {
        if certificate.der != self.leaf
            || headers
                .get("x-hive-directory-decision")
                .is_none_or(|value| value != self.credential.as_str())
            || headers.contains_key("authorization")
            || headers.contains_key("cookie")
            || input["organization"] != json!(self.org)
            || input["actor"]["issuer"] != PLATFORM_ISSUER
            || input["actor"]["subject"] != json!(self.user)
            || input["project"] != json!(self.project)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        match self.mode.load(Ordering::SeqCst) {
            0 => Json("independent").into_response(),
            1 => Json("mapped").into_response(),
            2 => Json("denied").into_response(),
            3 => Json("x".repeat(65)).into_response(),
            4 => Json("unsupported").into_response(),
            _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
}

async fn allowed(
    checker: &ProjectDirectoryChecker,
    subject: Subject,
    resource: ResourceRef,
    action: Permission,
) -> bool {
    checker.check(subject, action, resource).await.unwrap()
}

#[tokio::test]
#[serial]
async fn current_hive_decision_precedes_a_persistent_independent_grant() {
    let (fixture, _, _, _, _) = Box::pin(setup_test_server()).await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let material = files(root.path(), &token);
    let org = Uuid::new_v4();
    let user = Uuid::new_v4();
    let records = super::custody::Records::default();
    let project = seed_org_project(
        fixture.db(),
        &records,
        org,
        user,
        "private",
        "Directory grant",
    )
    .await;
    let expected = Arc::new(Expected {
        leaf: material.leaf,
        credential: token,
        org,
        project,
        user,
        mode: AtomicU8::new(0),
    });
    let peer = expected.clone();
    let router = Router::new().route(
        "/hive/internal/directory/v1/project-access",
        post(
            move |Extension(cert): Extension<PeerClientCertificate>,
                  headers: HeaderMap,
                  Json(input): Json<Value>| async move {
                peer.answer(&cert, &headers, &input)
            },
        ),
    );
    let ca = material.server.tls_client_ca_path.clone();
    let mut server = start_router_owned(router, material.server).await.unwrap();
    let origin = format!("https://{}", server.local_addrs()[0]);
    let make = |url: &str| {
        HttpOrganizationDirectory::new(url, &ca, &material.identity, &material.credential)
    };
    for bad in [
        "http://localhost",
        "https://user@localhost",
        "https://localhost/path",
        "https://localhost?x",
    ] {
        assert!(make(bad).is_err());
    }
    let resource = project_resource(project);
    let principal = platform_subject(user);
    let grants = Arc::new(InMemoryPermissionChecker::new());
    grants.allow(principal.clone(), Permission::Read, resource);
    let checker = ProjectDirectoryChecker {
        db: fixture.db(),
        independent: grants,
        directory: Arc::new(make(&origin).unwrap()),
    };
    let check = |action| allowed(&checker, principal.clone(), resource, action);
    assert!(check(Permission::Read).await);
    assert!(!check(Permission::Write).await);
    assert!(!allowed(&checker, Subject::new(user), resource, Permission::Read).await);
    expected.mode.store(1, Ordering::SeqCst);
    assert!(check(Permission::Write).await);
    assert!(!check(Permission::Admin).await);
    for mode in [2, 3, 4, 5] {
        expected.mode.store(mode, Ordering::SeqCst);
        assert!(!check(Permission::Read).await);
    }
    let now = Instant::now();
    server.request_shutdown(
        HttpShutdownBudget::new(now + Duration::from_secs(3), now + Duration::from_secs(5))
            .unwrap(),
    );
    assert!(!server.join().await.unwrap().forced);
    assert!(!check(Permission::Read).await);
}

fn content_reply(input: &Value, id: Uuid) -> Response {
    let protected = [("cache-control", "no-store")];
    let recovered = json!({"result":"recovered", "payload":"synthetic-content"});
    let operation = &input["operation"];
    match (input["revision"].as_i64(), operation["action"].as_str()) {
        (Some(1), Some("prepare"))
            if operation["payload"] == "synthetic-content" && operation["record"] == json!(id) =>
        {
            (protected, Json(json!({"result":"prepared","record":id}))).into_response()
        }
        (Some(1), Some("settle")) if operation["record"] == json!(id) => (
            protected,
            Json(json!({"result":"settled","record":id,"committed":true})),
        )
            .into_response(),
        (Some(1), Some("recover")) if operation["record"] == json!(id) => {
            (protected, Json(recovered)).into_response()
        }
        (Some(1), Some("append"))
            if operation["parts"]
                == json!([
                    {"record":id,"purpose":"draft","payload":"private-draft"}
                ]) =>
        {
            (protected, Json(json!({"result":"appended","records":[id]}))).into_response()
        }
        (Some(1), Some("read_part")) => (
            protected,
            Json(json!({
                "result":"part","record":id,"purpose":"draft","payload":"private-draft"
            })),
        )
            .into_response(),
        (Some(7), Some("append")) => (
            protected,
            Json(json!({
                "result":"appended","records":[Uuid::new_v4()]
            })),
        )
            .into_response(),
        (Some(2), _) => Json(recovered).into_response(),
        (Some(3), _) => (
            protected,
            Json(json!({"result":"prepared","record":Uuid::nil()})),
        )
            .into_response(),
        (Some(4), _) => (
            protected,
            Json(json!({"result":"recovered","payload":"x".repeat(16384)})),
        )
            .into_response(),
        (Some(5), _) => (
            protected,
            Json(json!({"result":"recovered","extra":true,"payload":"x"})),
        )
            .into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn material_receipts(client: &impl ProjectCustody, scope: ProjectScope<'_>, id: Uuid) {
    let parts = [MaterialPart {
        record: id,
        purpose: MaterialPurpose::Draft,
        payload: "private-draft",
    }];
    client.append(scope, &parts).await.unwrap();
    assert!(
        matches!(client.read_part(scope,id,MaterialPurpose::Draft).await, Ok(value) if value == "private-draft")
    );
    assert!(client
        .read_part(scope, id, MaterialPurpose::Message)
        .await
        .is_err());
    assert!(client
        .read_part(scope, Uuid::new_v4(), MaterialPurpose::Draft)
        .await
        .is_err());
    assert!(client
        .append(
            ProjectScope {
                revision: 7,
                ..scope
            },
            &parts
        )
        .await
        .is_err());
}

#[tokio::test]
#[serial]
async fn project_custody_transports_the_exact_principal_and_only_admits_scoped_private_replies() {
    let root = tempfile::tempdir().unwrap();
    let token = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let material = files(root.path(), &token());
    let key = token();
    let path = root.path().join("content");
    std::fs::write(&path, &key).unwrap();
    let actor = PrincipalRef::new(PLATFORM_ISSUER, Uuid::new_v4()).unwrap();
    let org = Uuid::new_v4();
    let project = Uuid::new_v4();
    let id = Uuid::new_v4();
    let expected = json!(actor);
    let router = Router::new().route(
        "/hive/internal/directory/v1/project-content",
        post(
            move |Extension(cert): Extension<PeerClientCertificate>,
                  headers: HeaderMap,
                  Json(input): Json<Value>| async move {
                if cert.der != material.leaf
                    || headers
                        .get("x-hive-project-custody")
                        .is_none_or(|value| value != key.as_str())
                    || [
                        "x-hive-directory-decision",
                        "cookie",
                        "authorization",
                        "origin",
                    ]
                    .iter()
                    .any(|name| headers.contains_key(*name))
                    || input["actor"] != expected
                    || input["organization"] != json!(org)
                    || input["project"] != json!(project)
                {
                    return StatusCode::FORBIDDEN.into_response();
                }
                content_reply(&input, id)
            },
        ),
    );
    let ca = material.server.tls_client_ca_path.clone();
    let mut server = start_router_owned(router, material.server).await.unwrap();
    let origin = format!("https://{}", server.local_addrs()[0]);
    let directory =
        HttpOrganizationDirectory::new(&origin, &ca, &material.identity, &material.credential)
            .unwrap();
    assert!(directory.custody(&material.credential).is_err());
    let client = directory.custody(path.to_str().unwrap()).unwrap();
    let scope = |revision| ProjectScope {
        organization: org,
        project,
        revision,
        actor: &actor,
    };
    client
        .prepare(scope(1), id, "synthetic-content")
        .await
        .unwrap();
    client.settle(scope(1), id, true).await.unwrap();
    assert!(client.settle(scope(1), id, false).await.is_err());
    assert!(client.settle(scope(1), Uuid::new_v4(), true).await.is_err());
    assert!(matches!(client.recover(scope(1), id).await, Ok(data) if data=="synthetic-content"));
    material_receipts(&client, scope(1), id).await;
    for revision in 2..=6 {
        assert!(client.recover(scope(revision), id).await.is_err());
        assert!(client
            .prepare(scope(revision), id, "synthetic-content")
            .await
            .is_err());
        assert!(client.settle(scope(revision), id, true).await.is_err());
    }
    let now = Instant::now();
    server.request_shutdown(
        HttpShutdownBudget::new(now + Duration::from_secs(3), now + Duration::from_secs(5))
            .unwrap(),
    );
    assert!(!server.join().await.unwrap().forced);
    assert!(client.recover(scope(1), id).await.is_err());
}
