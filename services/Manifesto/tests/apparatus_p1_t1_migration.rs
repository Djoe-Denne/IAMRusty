//! Apparatus P1 — T1 migration additive réversible (RED, TDD Phase C).
//!
//! Harness unique `common::setup_test_server` (5-tuple). `#[serial]` sur tout
//! test touchant `TestOpenFga`/wiremock. Arrange : `project` + Admin/Read uniquement.

mod common;
#[path = "fixtures/mod.rs"]
mod fixtures;

use std::ffi::OsStr;

use common::*;
use fixtures::DbFixtures;
use rustycog::permission::{Permission, ResourceRef};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

fn migration_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migration/src")
}

/// Fichier initial portant désormais le schéma Apparatus aplati.
fn apparatus_migrations() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(migration_dir()).expect("migration/src lisible");
    for entry in entries {
        let path = entry.expect("entrée lisible").path();
        if path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n == "m20241015_000001_initial_schema.rs")
        {
            out.push(path);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Gates purs (sans Docker) — RED : migration absente
// ---------------------------------------------------------------------------

#[test]
fn t1_migration_file_exists() {
    assert!(
        !apparatus_migrations().is_empty(),
        "RED T1 : fichier services/Manifesto/migration/src/m20241015_000001_initial_schema.rs absent"
    );
}

#[test]
fn t1_migration_declares_extension_shape() {
    let files = apparatus_migrations();
    assert!(
        !files.is_empty(),
        "RED T1 : migration absente, forme d'extension non déclarée"
    );
    let mut ok = false;
    for file in &files {
        let content = std::fs::read_to_string(file).expect("migration lisible");
        let lower = content.to_lowercase();
        if lower.contains("project_components")
            && lower.contains("digest")
            && lower.contains("source")
            && lower.contains("legacy")
            && lower.contains("managed")
        {
            ok = true;
        }
    }
    assert!(
        ok,
        "RED T1 : la migration doit référencer project_components.id + digest nullable + source legacy|managed"
    );
}

#[test]
fn t1_migration_registered_in_migrator() {
    let lib = migration_dir().join("lib.rs");
    let content = std::fs::read_to_string(&lib).expect("migration lib lisible");
    assert!(
        content.contains("m20241015_000001_initial_schema"),
        "RED T1 : Migrator ne référence pas le schéma initial"
    );
}

// ---------------------------------------------------------------------------
// Intégration DB (Postgres réel) — RED : extension absente
// ---------------------------------------------------------------------------

/// Table d'extension P1 (`apparatus_bindings`) ou RED explicite.
///
/// P2/P3 ont ajouté d'autres tables `apparatus_*` ; `apparatus_cleanup_jobs`
/// n'a pas de FK vers `project_components` par design (ADR-0006).
/// `LIKE '%apparatus%'` + `rows[0]` est non déterministe (CI a pris `cleanup_jobs`).
async fn require_extension_table(db: &Arc<sea_orm::DatabaseConnection>) -> String {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT table_name FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name = 'apparatus_bindings'"
                .to_owned(),
        ))
        .await
        .expect("information_schema lisible")
        .expect("RED T1 : table apparatus_bindings absente");
    row.try_get::<String>("", "table_name")
        .expect("table_name lisible")
}

#[tokio::test]
#[serial]
async fn t1_up_creates_one_to_one_extension_table() {
    let (fixture, _base_url, _client, _openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let db = fixture.db();
    let table = require_extension_table(&db).await;
    assert!(!table.is_empty(), "nom de table d'extension");
}

#[tokio::test]
#[serial]
async fn t1_extension_fk_targets_project_components_id_with_uniqueness() {
    let (fixture, _base_url, _client, _openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let db = fixture.db();
    let table = require_extension_table(&db).await;

    // FK vers project_components(id).
    let fks = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT kcu.column_name FROM information_schema.table_constraints tc \
                 JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name \
                 JOIN information_schema.constraint_column_usage ccu ON tc.constraint_name = ccu.constraint_name \
                 WHERE tc.table_name = '{table}' AND tc.constraint_type = 'FOREIGN KEY' \
                 AND ccu.table_name = 'project_components' AND ccu.column_name = 'id'"
            ),
        ))
        .await
        .expect("contraintes FK lisibles");
    assert!(
        !fks.is_empty(),
        "RED T1 : {table} doit référencer project_components(id) en FK"
    );
    let fk_col: String = fks[0].try_get("", "column_name").expect("colonne FK");

    // Unicité 1:1 sur la colonne FK (contrainte DB, pas `if` applicatif).
    let uniq = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT tc.constraint_name FROM information_schema.table_constraints tc \
                 JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name \
                 WHERE tc.table_name = '{table}' AND tc.constraint_type = 'UNIQUE' AND kcu.column_name = '{fk_col}'"
            ),
        ))
        .await
        .expect("contraintes UNIQUE lisibles");
    assert!(
        !uniq.is_empty(),
        "RED T1 : {table}.{fk_col} doit porter une contrainte UNIQUE (1:1)"
    );
}

#[tokio::test]
#[serial]
async fn t1_extension_digest_nullable_and_source_legacy_managed() {
    let (fixture, _base_url, _client, _openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let db = fixture.db();
    let table = require_extension_table(&db).await;

    let col = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT is_nullable FROM information_schema.columns WHERE table_name = '{table}' AND column_name = 'digest'"
            ),
        ))
        .await
        .expect("colonne digest lisible")
        .expect("RED T1 : colonne digest absente de la table d'extension");
    let nullable: String = col.try_get("", "is_nullable").expect("is_nullable");
    assert_eq!(nullable, "YES", "RED T1 : digest doit être nullable");

    let checks = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(
                "SELECT cc.check_clause FROM information_schema.table_constraints tc \
                 JOIN information_schema.check_constraints cc ON tc.constraint_name = cc.constraint_name \
                 WHERE tc.table_name = '{table}'"
            ),
        ))
        .await
        .expect("checks lisibles");
    let mut found = false;
    for row in &checks {
        let clause: String = row.try_get("", "check_clause").expect("check_clause");
        if clause.contains("legacy") && clause.contains("managed") {
            found = true;
        }
    }
    assert!(
        found,
        "RED T1 : {table}.source doit être contraint à legacy|managed"
    );
}

#[tokio::test]
#[serial]
async fn t1_existing_uniqueness_intact_after_migration() {
    // Garde verte : l'unicité (project_id, component_type) survit à la migration.
    let (fixture, base_url, client, openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let db = fixture.db();
    let owner_id = Uuid::new_v4();
    let (project, _member) = DbFixtures::create_project_with_owner(&db, owner_id)
        .await
        .expect("projet");
    openfga
        .allow(
            platform_subject(owner_id),
            Permission::Admin,
            ResourceRef::new("project", project.id()),
        )
        .await
        .expect("grant admin");
    let jwt = browser_subject(owner_id);
    let mut statuses = Vec::new();
    for _ in 0..2 {
        let resp = client
            .post(format!(
                "{}/api/projects/{}/components",
                base_url,
                project.id()
            ))
            .browser_session(&jwt)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({"component_type": "taskboard"}))
            .send()
            .await
            .expect("POST component");
        statuses.push(resp.status().as_u16());
    }
    assert_eq!(
        statuses,
        vec![201, 409],
        "unicité (project_id, component_type) intacte après migration"
    );
    let jwt2 = browser_subject(owner_id);
    openfga
        .allow(
            platform_subject(owner_id),
            Permission::Read,
            ResourceRef::new("project", project.id()),
        )
        .await
        .expect("grant read");
    let list = client
        .get(format!(
            "{}/api/projects/{}/components",
            base_url,
            project.id()
        ))
        .browser_session(&jwt2)
        .send()
        .await
        .expect("GET list");
    assert_eq!(list.status(), 200, "liste lisible après migration");
}

#[tokio::test]
#[serial]
async fn t1_migration_idempotent_up_and_clean_down_up() {
    use manifesto_migration::{Migrator, MigratorTrait};
    let (fixture, _base_url, _client, _openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let db = fixture.db();
    // Rejouer up sur base migrée : idempotent.
    Migrator::up(db.as_ref(), None)
        .await
        .expect("up idempotent");
    let table = require_extension_table(&db).await;
    // Later authority migrations forbid destructive downgrade (§13.5/B6).
    let refusal = Migrator::down(db.as_ref(), None)
        .await
        .expect_err("retained admission authority must refuse downgrade");
    assert!(refusal.to_string().contains("explicit retention decision"));
    assert_eq!(require_extension_table(&db).await, table);
    common::migration_roundtrip::assert_initial_schema_roundtrip(db.as_ref(), &[&table]).await;
    Migrator::up(db.as_ref(), None)
        .await
        .expect("up après down");
    let _ = require_extension_table(&db).await;
}

async fn connect_manifesto_nobypassrls_pool(
    admin_db: &sea_orm::DatabaseConnection,
    base_url: &str,
) -> (
    rustycog::db::DbConnectionPool,
    std::sync::Arc<sea_orm::DatabaseConnection>,
) {
    use manifesto_migration::{Migrator, MigratorTrait};
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use sea_orm_migration::SchemaManager;

    let cred = format!("rls_{}", uuid::Uuid::new_v4().simple());
    admin_db
        .execute_unprepared(&format!(
            "DO $$ BEGIN \
             IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN \
               CREATE ROLE manifesto_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS; \
             END IF; \
             ALTER ROLE manifesto_app WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS PASSWORD '{cred}'; \
             END $$;"
        ))
        .await
        .expect("provision manifesto_app NOBYPASSRLS role");
    let rls = Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261226_000001_tenant_rls_policies")
        .expect("manifesto RLS migration");
    rls.up(&SchemaManager::new(admin_db))
        .await
        .expect("apply manifesto_app RLS grants");
    let mut parsed = reqwest::Url::parse(base_url).expect("parse db url");
    parsed.set_username("manifesto_app").expect("set user");
    parsed.set_password(Some(&cred)).expect("set cred");
    let pool = rustycog::db::DbConnectionPool::new_from_url(parsed.as_str(), vec![])
        .await
        .expect("connect as manifesto_app");
    let conn = pool.get_write_connection();
    let role_check = conn
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_user = 'manifesto_app' AND NOT rolsuper AND NOT rolbypassrls AS ok \
             FROM pg_roles WHERE rolname = current_user",
        ))
        .await
        .expect("role check")
        .expect("role row");
    assert!(role_check.try_get::<bool>("", "ok").expect("bool"));
    (pool, conn)
}

async fn assert_manifesto_rls_isolation(
    app_db: &sea_orm::DatabaseConnection,
    user_a: uuid::Uuid,
    proj_b: uuid::Uuid,
) {
    use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

    let unscoped = app_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT count(*) AS cnt FROM projects",
        ))
        .await
        .expect("unscoped count")
        .expect("row");
    assert_eq!(unscoped.try_get::<i64>("", "cnt").expect("cnt"), 0);

    let txn = app_db.begin().await.expect("begin");
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT set_config('app.current_user_id', $1, true)",
        [user_a.to_string().into()],
    ))
    .await
    .expect("scope to user_a");
    let visible = txn
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT count(*) AS cnt FROM projects",
        ))
        .await
        .expect("scoped count")
        .expect("row");
    assert_eq!(visible.try_get::<i64>("", "cnt").expect("cnt"), 1);
    let cross_update = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE projects SET name = 'hijacked' WHERE id = $1",
            [proj_b.into()],
        ))
        .await
        .expect("cross update");
    assert_eq!(cross_update.rows_affected(), 0);
    txn.rollback().await.expect("rollback");
}

#[tokio::test]
#[serial]
async fn manifesto_app_nobypassrls_enforces_rls_and_supports_project_uow() {
    use manifesto_application::ProjectAuthorizationUnitOfWork;
    use manifesto_domain::entity::{Project, ProjectMember};
    use manifesto_domain::port::ProjectReadRepository;
    use manifesto_domain::value_objects::{MemberSource, OwnerType, Visibility};
    use manifesto_events::{ManifestoDomainEvent, ProjectCreatedEvent};
    use manifesto_infra::repository::ProjectReadRepositoryImpl;
    use manifesto_infra::transaction::ProjectAuthorizationUnitOfWorkImpl;

    let (fixture, _base_url, _client, _openfga, _components) =
        setup_test_server().await.expect("serveur de test");
    let database = fixture.database.as_ref().expect("database");
    let (app_pool, app_db) =
        connect_manifesto_nobypassrls_pool(fixture.db().as_ref(), &database.database_url).await;
    let uow =
        ProjectAuthorizationUnitOfWorkImpl::new(app_pool, rustycog::outbox::OutboxRecorder::new());
    let read_repo = ProjectReadRepositoryImpl::new(app_db.clone());

    let user_a = uuid::Uuid::new_v4();
    let user_b = uuid::Uuid::new_v4();
    let proj_a = Project::builder()
        .name("Private A".into())
        .owner_type(OwnerType::Personal)
        .owner_id(user_a)
        .created_by(user_a)
        .visibility(Visibility::Private)
        .build()
        .expect("project a");
    let proj_b = Project::builder()
        .name("Private B".into())
        .owner_type(OwnerType::Personal)
        .owner_id(user_b)
        .created_by(user_b)
        .visibility(Visibility::Private)
        .build()
        .expect("project b");
    for (proj, owner) in [(&proj_a, user_a), (&proj_b, user_b)] {
        let mut member = ProjectMember::new(proj.id, owner, MemberSource::Direct, Some(owner));
        member.is_owner = true;
        let ev = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
            proj.id,
            proj.name.clone(),
            proj.owner_type.as_str().into(),
            proj.owner_id,
            proj.created_by,
            proj.visibility.as_str().into(),
            proj.created_at,
        ));
        uow.create_project_with_owner_permissions(proj.clone(), member, &["project"], ev.into())
            .await
            .expect("create private project under manifesto_app NOBYPASSRLS");
    }

    let found_a = read_repo
        .find_by_id(&proj_a.id)
        .await
        .expect("scoped find_by_id")
        .expect("project a visible");
    assert_eq!(found_a.id, proj_a.id);
    assert_eq!(
        read_repo
            .find_by_owner(OwnerType::Personal, &user_a)
            .await
            .expect("scoped find_by_owner")
            .len(),
        1
    );

    let extra_user = uuid::Uuid::new_v4();
    let extra_member =
        ProjectMember::new(proj_a.id, extra_user, MemberSource::Direct, Some(user_a));
    uow.restore_or_insert_member_with_permission_and_event(
        extra_member,
        "project",
        "read",
        10,
        user_a,
    )
    .await
    .expect("scoped member UoW under manifesto_app NOBYPASSRLS");
    assert_manifesto_rls_isolation(app_db.as_ref(), user_a, proj_b.id).await;
}
