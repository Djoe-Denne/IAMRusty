//! An isolated PostgreSQL fixture exercises the actual Hive writer and pool.
use super::super::{writer::sql, ProtectedStore};
use super::{Binding, Mode, Record, Registry, TransitProfile};
use futures::FutureExt;
use hive_domain::port::custody::{Custody, Fault, Purpose, Scope};
use rustycog::testing::{
    common::start_service_testcontainer,
    testcontainers::{
        core::{ContainerPort::Tcp, Mount},
        runners::AsyncRunner,
        GenericImage, ImageExt,
    },
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use std::{net::TcpListener, panic::AssertUnwindSafe, sync::Arc, time::Duration};
use uuid::Uuid;

const SCHEMA: &str = "
CREATE ROLE vault_app NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
CREATE TABLE organizations (id uuid PRIMARY KEY);
CREATE TABLE hive_creation_intents (organization_id uuid PRIMARY KEY, choice text NOT NULL);
CREATE TABLE hive_custody (
    organization_id uuid PRIMARY KEY, generation bigint NOT NULL, policy jsonb NOT NULL
);
CREATE TABLE hive_protected_records (
    organization_id uuid NOT NULL, record_id uuid NOT NULL, object_id uuid NOT NULL,
    purpose text NOT NULL DEFAULT 'message', revision bigint NOT NULL,
    reference uuid NOT NULL DEFAULT gen_random_uuid(), key_version int NOT NULL DEFAULT 1,
    wrapped text NOT NULL DEFAULT ('vault:v1:' || repeat('A', 80)),
    nonce bytea NOT NULL DEFAULT decode(repeat('00', 12), 'hex'),
    ciphertext bytea NOT NULL DEFAULT decode(repeat('00', 17), 'hex'),
    PRIMARY KEY (organization_id, record_id)
);
GRANT SELECT ON organizations, hive_creation_intents TO vault_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON hive_protected_records, hive_custody TO vault_app;
ALTER TABLE hive_custody ENABLE ROW LEVEL SECURITY;
ALTER TABLE hive_custody FORCE ROW LEVEL SECURITY;
CREATE POLICY custody_owner ON hive_custody
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
ALTER TABLE hive_protected_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE hive_protected_records FORCE ROW LEVEL SECURITY;
CREATE POLICY record_owner ON hive_protected_records
    USING (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid)
    WITH CHECK (organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid);
";

const RECORD: Uuid = Uuid::from_bytes([7; 16]);
const OBJECT: Uuid = Uuid::from_bytes([8; 16]);

async fn seed(db: &DatabaseConnection, owner: Uuid, revision: i64) {
    db.execute_raw(sql(
        "WITH org AS (INSERT INTO organizations VALUES ($1) RETURNING id),
         intent AS (INSERT INTO hive_creation_intents SELECT id, 'shared' FROM org),
         policy AS (INSERT INTO hive_custody SELECT id, 1,
             '{\"mode\":\"shared\",\"phase\":\"setup_required\",\"active\":null}'::jsonb FROM org)
         INSERT INTO hive_protected_records (organization_id, record_id, object_id, revision)
         SELECT id, $2, $3, $4 FROM org",
        [owner.into(), RECORD.into(), OBJECT.into(), revision.into()],
    ))
    .await
    .unwrap();
}

async fn unscoped(db: &DatabaseConnection) -> i32 {
    let row = db
        .query_one_raw(sql(
            "SELECT pg_backend_pid() AS pid,
                 NULLIF(current_setting('app.current_org_id', true),'') IS NULL AS cleared,
                 (SELECT count(*) FROM hive_protected_records) AS visible,
                 current_user = 'vault_app' AND NOT rolsuper AND NOT rolbypassrls
                     AND NOT rolcreatedb AND NOT rolcreaterole AS restricted
             FROM pg_roles WHERE rolname=current_user",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(row.try_get::<bool>("", "restricted").unwrap());
    assert!(row.try_get::<bool>("", "cleared").unwrap());
    assert_eq!(row.try_get::<i64>("", "visible").unwrap(), 0);
    row.try_get("", "pid").unwrap()
}

async fn scoped_use(store: &ProtectedStore, owner: Uuid, revision: i64, pid: i32) {
    let scope = Scope {
        organization: owner,
        object: OBJECT,
        purpose: Purpose::Message,
        revision,
    };
    let record = store.find(scope, RECORD).await.unwrap();
    assert_eq!(record.scope, scope);
    // Both tenants have the same object and record IDs. Custody is not ready.
    assert!(matches!(
        store.recover(scope, RECORD).await,
        Err(Fault::Denied)
    ));
    let current = store.current(owner).await.unwrap();
    let tx = store.fence(&current, None).await.unwrap();
    let rows = tx
        .transaction()
        .query_all_raw(sql(
            "SELECT revision, pg_backend_pid() AS pid FROM hive_protected_records",
            [],
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].try_get::<i64>("", "revision").unwrap(), revision);
    assert_eq!(rows[0].try_get::<i32>("", "pid").unwrap(), pid);
    for (statement, expected) in [
        (
            "UPDATE hive_protected_records SET revision=revision WHERE revision=$1",
            0,
        ),
        ("DELETE FROM hive_protected_records WHERE revision=$1", 0),
        (
            "UPDATE hive_protected_records SET revision=revision WHERE revision<>$1",
            1,
        ),
    ] {
        let result = tx
            .transaction()
            .execute_raw(sql(statement, [(3_i64 - revision).into()]))
            .await
            .unwrap();
        assert_eq!(result.rows_affected(), expected);
    }
    tx.commit().await.unwrap();
}

async fn exercise(db: Arc<DatabaseConnection>) {
    db.execute_unprepared(SCHEMA).await.unwrap();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    seed(&db, a, 1).await;
    seed(&db, b, 2).await;
    db.execute_unprepared("SET ROLE vault_app").await.unwrap();
    let pid = unscoped(&db).await;
    let store = ProtectedStore::new(db.clone(), &[]).unwrap();
    assert!(matches!(
        store.current(Uuid::new_v4()).await,
        Err(Fault::Denied)
    ));
    for (owner, revision) in [(a, 1), (b, 2)] {
        scoped_use(&store, owner, revision, pid).await;
        assert_eq!(unscoped(&db).await, pid);
    }
    let current = store.current(a).await.unwrap();
    let tx = store.fence(&current, None).await.unwrap();
    let foreign = tx
        .transaction()
        .query_one_raw(sql("SELECT $1::uuid AS organization_id", [b.into()]))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        Record::from_row(&tx, &foreign),
        Err(Fault::Denied)
    ));
    let insert = "INSERT INTO hive_protected_records
                  (organization_id, record_id, object_id, revision)
                  VALUES ($1, gen_random_uuid(), gen_random_uuid(), 3)";
    let allowed = tx
        .transaction()
        .execute_raw(sql(insert, [a.into()]))
        .await
        .unwrap();
    assert_eq!(allowed.rows_affected(), 1);
    let denied = tx.transaction().execute_raw(sql(insert, [b.into()])).await;
    assert!(matches!(denied, Err(e) if e.to_string().contains("row-level security")));
    tx.rollback().await.unwrap();
    assert_eq!(unscoped(&db).await, pid);
    let tx = store.fence(&current, None).await.unwrap();
    drop(tx);
    assert_eq!(unscoped(&db).await, pid);
    let tx = store.fence(&current, None).await.unwrap();
    tx.transaction()
        .execute_raw(sql("UPDATE hive_custody SET generation=generation+1", []))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(
        store.fence(&current, None).await,
        Err(Fault::Conflict)
    ));
    assert_eq!(store.current(b).await.unwrap().generation, 1);
    assert_eq!(unscoped(&db).await, pid);

    // Only the disposable cluster below is used. Keep ordinary SELECT
    // available while making the very first scope initialization fail.
    let fresh = store.current(a).await.unwrap();
    db.execute_unprepared(
        "RESET ROLE;
         REVOKE EXECUTE ON FUNCTION pg_catalog.set_config(text, text, boolean) FROM PUBLIC;
         SET ROLE vault_app",
    )
    .await
    .unwrap();
    assert!(matches!(
        store.fence(&fresh, None).await,
        Err(Fault::Storage)
    ));
    assert_eq!(unscoped(&db).await, pid);
}

#[tokio::test]
#[serial_test::serial]
#[ignore = "requires an owned PostgreSQL 15 fixture under the native integration runner"]
async fn scoped_writer_reuses_one_connection_without_carrying_a_tenant() {
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let name = format!("hive_test-vault-{}", Uuid::new_v4().simple());
    let ephemeral = Uuid::new_v4().simple().to_string();
    let request = GenericImage::new("postgres", "15-alpine")
        .with_env_var("POSTGRES_PASSWORD", &ephemeral)
        .with_mount(Mount::tmpfs_mount("/var/lib/postgresql/data"))
        .with_container_name(&name)
        .with_mapped_port(port, Tcp(5432));
    let owned = start_service_testcontainer(request.start(), "postgres", &name, port)
        .await
        .expect("start isolated PostgreSQL fixture");
    let result = AssertUnwindSafe(async {
        assert_eq!(owned.mapped_port(Tcp(5432)).await.unwrap(), port);
        let db = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let mut options = ConnectOptions::new(format!(
                    "postgres://postgres:{ephemeral}@127.0.0.1:{port}/postgres"
                ));
                options
                    .max_connections(1)
                    .min_connections(1)
                    .connect_timeout(Duration::from_secs(5))
                    .acquire_timeout(Duration::from_secs(5))
                    .sqlx_logging(false);
                if let Ok(db) = Database::connect(options).await {
                    if db.query_one_raw(sql("SELECT 1", [])).await.is_ok() {
                        break db;
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .expect("PostgreSQL readiness timeout");
        owned.ready().unwrap();
        exercise(Arc::new(db)).await;
    })
    .catch_unwind()
    .await;
    owned.stop().await.unwrap();
    owned.rm().await.unwrap();
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

#[test]
fn returned_record_must_match_the_admitted_resource_including_shared_mode() {
    let owner = Uuid::new_v4();
    let record = Record {
        registered_owner: owner,
        scope: Scope {
            organization: owner,
            object: Uuid::new_v4(),
            revision: 1,
            purpose: Purpose::Project,
        },
        id: Uuid::new_v4(),
        reference: Uuid::new_v4(),
        version: 1,
        wrapped: String::new(),
        nonce: Vec::new(),
        ciphertext: Vec::new(),
    };
    let scope = record.scope;
    assert!(record.require_identity(scope, record.id).is_ok());
    for requested in [
        Scope {
            organization: Uuid::new_v4(),
            ..scope
        },
        Scope {
            object: Uuid::new_v4(),
            ..scope
        },
        Scope {
            revision: 2,
            ..scope
        },
        Scope {
            purpose: Purpose::History,
            ..scope
        },
    ] {
        assert!(record.require_identity(requested, record.id).is_err());
    }
    assert!(record.require_identity(scope, Uuid::new_v4()).is_err());
}

#[tokio::test]
async fn shared_provider_never_supplies_a_missing_or_different_owner() {
    let owner = Uuid::new_v4();
    let reference = Uuid::new_v4();
    let profile = TransitProfile {
        reference: reference.to_string(),
        organization: None,
        mode: "shared".into(),
        origin: "https://transit.invalid".into(),
        tls_group: "X25519MLKEM768".into(),
        key: "shared".into(),
        ca_file: "not-mounted.crt".into(),
        token_file: "not-mounted.token".into(),
    };
    let registry = Registry::new(&[profile]).unwrap();
    let provider = registry
        .select(owner, Mode::Shared, Some(reference))
        .unwrap();
    let stored = serde_json::json!({
        "reference": reference,
        "fingerprint": provider.fingerprint,
        "version": 1,
        "probe": "synthetic",
        "digest": vec![0_u8; 32]
    });
    let mut binding: Binding = serde_json::from_value(stored.clone()).unwrap();
    let scope = Scope {
        organization: owner,
        object: OBJECT,
        revision: 1,
        purpose: Purpose::Project,
    };
    assert!(matches!(
        Record::seal(scope, b"synthetic", provider, &binding).await,
        Err(Fault::Integrity)
    ));
    binding.registered_owner = owner;
    assert_eq!(serde_json::to_value(&binding).unwrap(), stored);
    assert!(matches!(
        Record::seal(scope, b"synthetic", provider, &binding).await,
        Err(Fault::Unavailable)
    ));
    let other = Scope {
        organization: Uuid::new_v4(),
        ..scope
    };
    assert!(matches!(
        Record::seal(other, b"synthetic", provider, &binding).await,
        Err(Fault::Integrity)
    ));
    let record = Record {
        registered_owner: owner,
        scope: other,
        id: RECORD,
        reference,
        version: 1,
        wrapped: format!("vault:v1:{}", "A".repeat(80)),
        nonce: vec![0; 12],
        ciphertext: vec![0; 17],
    };
    assert!(matches!(record.open(provider).await, Err(Fault::Integrity)));
}
