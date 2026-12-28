use async_trait::async_trait;
use authorization_journal::{
    private::{hive_routes, manifesto_routes, DnsSanPeerVerifier, Endpoint},
    Audience, Binding, Cursor, Delta, Entry, Error as JournalError, Feed, Grant, Head,
    JournalEvent, Level, OrganizationEvidence, OrganizationProof, Page, Position, Principal,
    Projection, Question, Root, Writer,
};
use axum::{routing::post, Json, Router};
use chrono::{DateTime, Utc};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustycog::{
    config::{LoggingConfig, OpenFgaClientConfig, QueueConfig},
    core::error::ServiceError,
    events::{DomainEvent, EventHandler},
    permission::PrincipalPolicy,
};
use sentinel_sync::{
    authorization::Recovery,
    config::{AuthorizationConfig, IdempotencyConfig, SentinelSyncConfig},
    fga_client::OpenFgaWriteClient,
    handler::SyncEventHandler,
};
use serial_test::serial;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, RwLock,
    },
    time::Duration,
};
use tempfile::TempDir;
use testcontainers::{runners::AsyncRunner, ImageExt};
use testcontainers_modules::postgres::Postgres;
use uuid::Uuid;

#[derive(Debug)]
struct BaseEvent {
    id: Uuid,
    aggregate: Uuid,
    metadata: HashMap<String, String>,
}

impl BaseEvent {
    fn tagged(id: Uuid, aggregate: Uuid, position: Position) -> Self {
        let plain = Self {
            id,
            aggregate,
            metadata: HashMap::new(),
        };
        let metadata = JournalEvent::new(&plain, position).unwrap().metadata();
        Self {
            id,
            aggregate,
            metadata,
        }
    }
}

impl DomainEvent for BaseEvent {
    fn event_type(&self) -> &'static str {
        "member_joined"
    }
    fn event_id(&self) -> Uuid {
        self.id
    }
    fn aggregate_id(&self) -> Uuid {
        self.aggregate
    }
    fn occurred_at(&self) -> DateTime<Utc> {
        Utc::now()
    }
    fn version(&self) -> u32 {
        1
    }
    fn to_json(&self) -> Result<String, ServiceError> {
        Ok(serde_json::json!({ "id": self.id }).to_string())
    }
    fn metadata(&self) -> HashMap<String, String> {
        self.metadata.clone()
    }
}

struct MemoryWriter {
    stream: Uuid,
    entries: RwLock<BTreeMap<(Uuid, i64), Entry>>,
    projected: RwLock<BTreeMap<Uuid, i64>>,
    fail_ack: AtomicBool,
}

impl MemoryWriter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stream: Uuid::new_v4(),
            entries: RwLock::new(BTreeMap::new()),
            projected: RwLock::new(BTreeMap::new()),
            fail_ack: AtomicBool::new(false),
        })
    }

    fn insert(
        &self,
        root: Root,
        generation: i64,
        audience: Audience,
        delta: Delta,
    ) -> (Position, Uuid) {
        let event_id = Uuid::new_v4();
        let pos = Position {
            stream: self.stream,
            root,
            generation,
            mutation: Uuid::new_v4(),
        };
        let entry = Entry {
            position: pos,
            audience,
            events: vec![event_id],
            delta,
        };
        self.entries
            .write()
            .unwrap()
            .insert((root.id(), generation), entry);
        (pos, event_id)
    }

    fn projected_of(&self, root_id: Uuid) -> i64 {
        self.projected
            .read()
            .unwrap()
            .get(&root_id)
            .copied()
            .unwrap_or(0)
    }
}

#[async_trait]
impl Projection for MemoryWriter {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, JournalError> {
        self.entries
            .read()
            .unwrap()
            .get(&(root.id(), generation))
            .cloned()
            .ok_or(JournalError::Gap)
    }

    async fn acknowledge(&self, position: Position) -> Result<(), JournalError> {
        if self.fail_ack.load(Ordering::SeqCst) {
            return Err(JournalError::Unavailable);
        }
        let mut proj = self.projected.write().unwrap();
        let cur = proj.get(&position.root.id()).copied().unwrap_or(0);
        if position.generation <= cur {
            drop(proj);
            return Ok(());
        }
        if position.generation != cur + 1 {
            drop(proj);
            return Err(JournalError::Gap);
        }
        proj.insert(position.root.id(), position.generation);
        drop(proj);
        Ok(())
    }

    async fn pending(&self, after: Option<Uuid>) -> Result<Vec<Position>, JournalError> {
        let mut roots: BTreeMap<Uuid, Position> = BTreeMap::new();
        {
            let entries = self.entries.read().unwrap();
            let proj = self.projected.read().unwrap();
            for ((root_id, generation), entry) in entries.iter() {
                let cur = proj.get(root_id).copied().unwrap_or(0);
                if *generation == cur + 1 && after.is_none_or(|a| *root_id > a) {
                    roots.entry(*root_id).or_insert(entry.position);
                }
            }
            drop(proj);
            drop(entries);
        }
        Ok(roots.into_values().collect())
    }
}

#[async_trait]
impl Feed for MemoryWriter {
    async fn heartbeat(&self) -> Result<Cursor, JournalError> {
        Ok(Cursor {
            stream: self.stream,
            offset: 0,
        })
    }
    async fn replay(&self, after: Cursor) -> Result<Page, JournalError> {
        Ok(Page {
            through: after,
            notices: vec![],
        })
    }
}

#[async_trait]
impl OrganizationProof for MemoryWriter {
    async fn prove(&self, question: Question) -> Result<OrganizationEvidence, JournalError> {
        Ok(OrganizationEvidence {
            question,
            stream: self.stream,
            resource: Head::default(),
            principal: None,
            level: None,
        })
    }
}

async fn start_fga_stub() -> (u16, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    use std::collections::HashSet;

    let writes = Arc::new(AtomicUsize::new(0));
    let store: Arc<RwLock<HashSet<(String, String, String)>>> = Arc::default();
    let app = Router::new()
        .route(
            "/stores/{store_id}/write",
            post({
                let writes = writes.clone();
                let store = store.clone();
                move |Json(body): Json<serde_json::Value>| {
                    let writes = writes.clone();
                    let store = store.clone();
                    async move {
                        writes.fetch_add(1, Ordering::SeqCst);
                        let mut tuples = store.write().unwrap();
                        for path in ["deletes", "writes"] {
                            if let Some(arr) = body
                                .get(path)
                                .and_then(|v| v.get("tuple_keys"))
                                .and_then(serde_json::Value::as_array)
                            {
                                for k in arr {
                                    let key = (
                                        k["user"].as_str().unwrap_or_default().to_owned(),
                                        k["relation"].as_str().unwrap_or_default().to_owned(),
                                        k["object"].as_str().unwrap_or_default().to_owned(),
                                    );
                                    if path == "writes" {
                                        tuples.insert(key);
                                    } else {
                                        tuples.remove(&key);
                                    }
                                }
                            }
                        }
                        drop(tuples);
                        Json(serde_json::json!({}))
                    }
                }
            }),
        )
        .route(
            "/stores/{store_id}/read",
            post({
                let store = store.clone();
                move |Json(body): Json<serde_json::Value>| {
                    let store = store.clone();
                    async move {
                        let k = &body["tuple_key"];
                        let key = (
                            k["user"].as_str().unwrap_or_default().to_owned(),
                            k["relation"].as_str().unwrap_or_default().to_owned(),
                            k["object"].as_str().unwrap_or_default().to_owned(),
                        );
                        let present = store.read().unwrap().contains(&key);
                        if present {
                            let mut key_obj = k.clone();
                            if let Some(map) = key_obj.as_object_mut() {
                                map.insert("condition".into(), serde_json::Value::Null);
                            }
                            Json(serde_json::json!({
                                "tuples": [{ "key": key_obj }],
                                "continuation_token": ""
                            }))
                        } else {
                            Json(serde_json::json!({
                                "tuples": [],
                                "continuation_token": ""
                            }))
                        }
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, writes, task)
}

async fn start_writer_mtls(
    dir: &TempDir,
    binding: Binding,
    hive: Arc<MemoryWriter>,
    manifesto: Arc<MemoryWriter>,
) -> (rustycog::http::OwnedHttpServer, Endpoint) {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let ca_path = dir.path().join("ca.crt");
    std::fs::write(&ca_path, ca.pem()).unwrap();

    let srv_key = KeyPair::generate().unwrap();
    let mut srv_params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    srv_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let srv = srv_params.signed_by(&srv_key, &ca, &ca_key).unwrap();
    let srv_crt = dir.path().join("srv.crt");
    let srv_key_p = dir.path().join("srv.key");
    std::fs::write(&srv_crt, srv.pem()).unwrap();
    std::fs::write(&srv_key_p, srv_key.serialize_pem()).unwrap();

    let cli_key = KeyPair::generate().unwrap();
    let mut cli_params = CertificateParams::new(vec!["sentinel.local".into()]).unwrap();
    let start = std::time::SystemTime::now() - Duration::from_secs(60);
    cli_params.not_before = start.into();
    cli_params.not_after = (start + Duration::from_secs(1801)).into();
    cli_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    cli_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let cli = cli_params.signed_by(&cli_key, &ca, &ca_key).unwrap();
    let cli_path = dir.path().join("sentinel.pem");
    std::fs::write(
        &cli_path,
        format!("{}{}", cli.pem(), cli_key.serialize_pem()),
    )
    .unwrap();

    let verifier = Arc::new(DnsSanPeerVerifier::new("sentinel.local".into(), None, &[]).unwrap());
    let router = hive_routes(
        binding.clone(),
        verifier.clone(),
        hive.clone(),
        hive.clone(),
        hive,
    )
    .unwrap()
    .merge(manifesto_routes(binding, verifier, manifesto).unwrap());
    let server = rustycog::http::start_router_owned(
        router,
        rustycog::config::ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            tls_enabled: true,
            tls_port: 0,
            tls_require_client_cert: true,
            tls_cert_path: srv_crt.to_string_lossy().into_owned(),
            tls_key_path: srv_key_p.to_string_lossy().into_owned(),
            tls_client_ca_path: ca_path.to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();
    let ep = Endpoint {
        origin: format!("https://localhost:{}", server.local_addrs()[0].port()),
        ca_file: ca_path.to_string_lossy().into_owned(),
        identity_file: cli_path.to_string_lossy().into_owned(),
    };
    (server, ep)
}

async fn exercise_projection_flow(
    recovery: &Recovery,
    fga: OpenFgaWriteClient,
    fga_writes: &AtomicUsize,
    hive_writer: &MemoryWriter,
    manifesto_writer: &MemoryWriter,
    policy: &PrincipalPolicy,
) {
    let handler = SyncEventHandler::new(vec![], recovery.events.clone(), fga)
        .with_authorization(recovery.projection.clone());
    let org = Uuid::new_v4();
    let alice = Principal {
        issuer: policy.platform_issuer.clone(),
        subject: Uuid::new_v4(),
    };
    let grant = Grant::Organization {
        principal: alice.clone(),
        level: Level::Write,
    };
    let _g1 = hive_writer.insert(
        Root::Organization(org),
        1,
        Audience::Principal(alice.clone()),
        Delta {
            removed: vec![],
            added: vec![grant.clone()],
        },
    );
    let (pos2, evt2) = hive_writer.insert(
        Root::Organization(org),
        2,
        Audience::Principal(alice),
        Delta {
            removed: vec![grant],
            added: vec![],
        },
    );
    let tagged2 = BaseEvent::tagged(evt2, org, pos2);
    handler.handle_event(Box::new(tagged2)).await.unwrap();
    assert_eq!(hive_writer.projected_of(org), 2);
    assert_eq!(fga_writes.load(Ordering::SeqCst), 2);

    let dup2 = BaseEvent::tagged(evt2, org, pos2);
    handler.handle_event(Box::new(dup2)).await.unwrap();
    assert_eq!(fga_writes.load(Ordering::SeqCst), 2);

    let proj = Uuid::new_v4();
    let _p1 = manifesto_writer.insert(
        Root::Project(proj),
        1,
        Audience::All,
        Delta {
            removed: vec![],
            added: vec![Grant::Public],
        },
    );
    manifesto_writer.fail_ack.store(true, Ordering::SeqCst);
    assert!(recovery
        .catch_up_once(Writer::Manifesto, None)
        .await
        .unwrap()
        .is_none());
    assert_eq!(manifesto_writer.projected_of(proj), 0);
    assert_eq!(fga_writes.load(Ordering::SeqCst), 3);

    manifesto_writer.fail_ack.store(false, Ordering::SeqCst);
    assert_eq!(recovery.retry_outstanding_once().await.unwrap(), 1);
    assert_eq!(manifesto_writer.projected_of(proj), 1);
    assert_eq!(fga_writes.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[serial]
async fn durable_projection_orders_gaps_recovers_pending_and_retries_lost_acks() {
    let pg = Postgres::default()
        .with_tag("15-alpine")
        .start()
        .await
        .expect("start Postgres");
    let pg_port = pg.get_host_port_ipv4(5432).await.unwrap();
    let db_url = format!("postgres://postgres:postgres@127.0.0.1:{pg_port}/postgres");
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let (fga_port, fga_writes, fga_task) = start_fga_stub().await;
    let openfga = OpenFgaClientConfig {
        scheme: "http".into(),
        host: "127.0.0.1".into(),
        port: fga_port,
        store_id: "store-1".into(),
        authorization_model_id: Some("model-1".into()),
        api_token: None,
        cache_ttl_seconds: Some(0),
    };
    let fga = OpenFgaWriteClient::new(openfga.clone()).unwrap();
    let bad_cfg = SentinelSyncConfig {
        logging: LoggingConfig::default(),
        queue: QueueConfig::Disabled,
        openfga,
        principal: policy.clone(),
        idempotency: IdempotencyConfig::default(),
        authorization: None,
    };
    assert!(Recovery::open(&bad_cfg, fga.clone()).await.is_err());

    let dir = TempDir::new().unwrap();
    let hive_writer = MemoryWriter::new();
    let manifesto_writer = MemoryWriter::new();
    let binding = Binding {
        store_id: "store-1".into(),
        model_id: Some("model-1".into()),
        principal: policy.clone(),
    };
    let (mut server, ep) =
        start_writer_mtls(&dir, binding, hive_writer.clone(), manifesto_writer.clone()).await;
    let cfg = SentinelSyncConfig {
        idempotency: IdempotencyConfig {
            backend: "postgres".into(),
            database_url: Some(db_url),
        },
        authorization: Some(AuthorizationConfig {
            hive: ep.clone(),
            manifesto: ep,
        }),
        ..bad_cfg
    };
    let recovery = Recovery::open(&cfg, fga.clone()).await.unwrap();
    exercise_projection_flow(
        &recovery,
        fga,
        &fga_writes,
        &hive_writer,
        &manifesto_writer,
        &policy,
    )
    .await;
    fga_task.abort();
    let now = tokio::time::Instant::now();
    let budget = rustycog::http::HttpShutdownBudget::new(
        now + Duration::from_secs(1),
        now + Duration::from_secs(2),
    )
    .unwrap();
    server.request_shutdown(budget);
    let _ = server.wait_for_server_exit().await;
}

async fn seed_manifesto_reconcile_schema(
    db: &sea_orm::DatabaseConnection,
    org_id: Uuid,
    user_ids: &[Uuid; 3],
    project_ids: &[Uuid; 3],
    comp_ids: &[Uuid; 3],
) {
    use sea_orm::{ConnectionTrait as _, DbBackend, Statement};

    let schema = r"
CREATE TABLE projects (
    id UUID PRIMARY KEY, owner_type TEXT NOT NULL, owner_id UUID NOT NULL,
    visibility TEXT NOT NULL, status TEXT NOT NULL
);
CREATE TABLE project_components (id UUID PRIMARY KEY, project_id UUID NOT NULL);
CREATE TABLE project_members (
    id UUID PRIMARY KEY, project_id UUID NOT NULL, user_id UUID NOT NULL,
    is_owner BOOLEAN NOT NULL, removed_at TIMESTAMPTZ NULL
);
CREATE TABLE resources (id UUID PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE permissions (id UUID PRIMARY KEY, level TEXT NOT NULL);
CREATE TABLE role_permissions (id UUID PRIMARY KEY, resource_id UUID NOT NULL, permission_id UUID NOT NULL);
CREATE TABLE project_member_role_permissions (member_id UUID NOT NULL, role_permission_id UUID NOT NULL);
    ";
    db.execute_unprepared(schema).await.expect("create schema");
    let (res_id, perm_id, rp_id) = (
        Uuid::from_u128(41),
        Uuid::from_u128(51),
        Uuid::from_u128(61),
    );
    for (sql, vals) in [
        (
            "INSERT INTO resources (id, name) VALUES ($1, 'project')",
            vec![res_id.into()],
        ),
        (
            "INSERT INTO permissions (id, level) VALUES ($1, 'read')",
            vec![perm_id.into()],
        ),
        (
            "INSERT INTO role_permissions (id, resource_id, permission_id) VALUES ($1, $2, $3)",
            vec![rp_id.into(), res_id.into(), perm_id.into()],
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vals,
        ))
        .await
        .unwrap();
    }
    let member_ids = [
        Uuid::from_u128(31),
        Uuid::from_u128(32),
        Uuid::from_u128(33),
    ];
    for (idx, pid) in project_ids.iter().enumerate() {
        let (owner_type, visibility) = if idx == 0 {
            ("personal", "public")
        } else {
            ("organization", "internal")
        };
        for (sql, vals) in [
            (
                "INSERT INTO projects (id, owner_type, owner_id, visibility, status) VALUES ($1, $2, $3, $4, 'active')",
                vec![(*pid).into(), owner_type.into(), org_id.into(), visibility.into()],
            ),
            (
                "INSERT INTO project_components (id, project_id) VALUES ($1, $2)",
                vec![comp_ids[idx].into(), (*pid).into()],
            ),
            (
                "INSERT INTO project_members (id, project_id, user_id, is_owner) VALUES ($1, $2, $3, true)",
                vec![member_ids[idx].into(), (*pid).into(), user_ids[idx].into()],
            ),
            (
                "INSERT INTO project_member_role_permissions (member_id, role_permission_id) VALUES ($1, $2)",
                vec![member_ids[idx].into(), rp_id.into()],
            ),
        ] {
            db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres, sql, vals))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
#[serial]
async fn reconcile_keyset_pagination_streams_multiple_pages_from_postgres() {
    use sea_orm::Database;
    use sentinel_sync::{fga_client::Tuple, reconcile::load_desired_tuples_with_page_size};

    let container = Postgres::default()
        .with_tag("16-alpine")
        .start()
        .await
        .expect("start postgres for reconcile keyset test");
    let port = container.get_host_port_ipv4(5432).await.expect("pg port");
    let db_url = format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres");
    let db = Database::connect(&db_url).await.expect("connect pg");

    let org_id = Uuid::from_u128(100);
    let user_ids = [Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3)];
    let project_ids = [
        Uuid::from_u128(11),
        Uuid::from_u128(12),
        Uuid::from_u128(13),
    ];
    let comp_ids = [
        Uuid::from_u128(21),
        Uuid::from_u128(22),
        Uuid::from_u128(23),
    ];
    seed_manifesto_reconcile_schema(&db, org_id, &user_ids, &project_ids, &comp_ids).await;

    // Page size 2 forces multi-page keyset cursors on all 5 queries (3 rows each).
    let tuples = load_desired_tuples_with_page_size(&db, 2)
        .await
        .expect("load desired tuples across multiple keyset pages");
    assert!(tuples.contains(&Tuple::wildcard_user("project", project_ids[0], "viewer")));
    assert!(tuples.contains(&Tuple::userset(
        "project",
        project_ids[1],
        "viewer",
        "organization",
        org_id,
        "viewer"
    )));
    assert!(tuples.contains(&Tuple::object(
        "project",
        project_ids[2],
        "organization",
        "organization",
        org_id
    )));
    for idx in 0..3 {
        assert!(tuples.contains(&Tuple::user(
            "project",
            project_ids[idx],
            "owner",
            user_ids[idx]
        )));
        assert!(tuples.contains(&Tuple::user(
            "project",
            project_ids[idx],
            "viewer",
            user_ids[idx]
        )));
        assert!(tuples.contains(&Tuple::object(
            "component",
            comp_ids[idx],
            "project",
            "project",
            project_ids[idx]
        )));
    }
    assert_eq!(tuples.len(), 14);
}
