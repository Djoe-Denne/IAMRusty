//! PostgreSQL + `OpenFGA` integration tests for Manifesto project succession, archival/unarchival, and STORY-016 erasure (ADR 0425).

mod common;
#[path = "fixtures/mod.rs"]
mod fixtures;

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::{
    browser_gateway, browser_subject, platform_subject, setup_with_peers, BrowserSessionRequest,
    PLATFORM_ISSUER,
};
use fixtures::DbFixtures;
use manifesto_domain::{
    DirectoryVerdict, MaterialPart, MaterialPurpose, OrgAdminCandidate, OrganizationDirectory,
    ProjectCustody, ProjectScope,
};
use manifesto_setup::ManifestoOutboundOverrides;
use reqwest::{Client, StatusCode};
use rustycog::core::error::DomainError;
use rustycog::permission::{Permission, PrincipalRef, ResourceRef};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Default)]
struct FakeOrgDirectory {
    archived: Mutex<HashMap<Uuid, bool>>,
    admins: Mutex<HashMap<Uuid, Vec<OrgAdminCandidate>>>,
}

impl FakeOrgDirectory {
    fn set_archived(&self, org_id: Uuid, value: bool) {
        self.archived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(org_id, value);
    }

    fn set_admins(&self, org_id: Uuid, admins: Vec<OrgAdminCandidate>) {
        self.admins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(org_id, admins);
    }
}

#[async_trait]
impl OrganizationDirectory for FakeOrgDirectory {
    async fn project_reads(
        &self,
        _organization: Uuid,
        _actor: &PrincipalRef,
    ) -> Result<Option<BTreeSet<Uuid>>, DomainError> {
        Ok(Some(BTreeSet::new()))
    }

    async fn decision(
        &self,
        _organization: Uuid,
        _actor: &PrincipalRef,
        _project: Option<Uuid>,
        _action: Permission,
    ) -> Result<DirectoryVerdict, DomainError> {
        Ok(DirectoryVerdict::Independent)
    }

    async fn is_organization_archived(&self, organization: Uuid) -> Result<bool, DomainError> {
        Ok(*self
            .archived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&organization)
            .unwrap_or(&false))
    }

    async fn list_active_admins(
        &self,
        organization: Uuid,
    ) -> Result<Vec<OrgAdminCandidate>, DomainError> {
        Ok(self
            .admins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&organization)
            .cloned()
            .unwrap_or_default())
    }
}

#[derive(Default)]
struct FakeProjectCustody {
    erased_records: Mutex<Vec<Uuid>>,
}

impl FakeProjectCustody {
    fn erased(&self) -> Vec<Uuid> {
        self.erased_records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ProjectCustody for FakeProjectCustody {
    async fn prepare(
        &self,
        _scope: ProjectScope<'_>,
        _record: Uuid,
        _payload: &str,
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn settle(
        &self,
        _scope: ProjectScope<'_>,
        _record: Uuid,
        _committed: bool,
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn recover(
        &self,
        _scope: ProjectScope<'_>,
        _record: Uuid,
    ) -> Result<String, DomainError> {
        Ok(String::new())
    }
    async fn append(
        &self,
        _scope: ProjectScope<'_>,
        _parts: &[MaterialPart<'_>],
    ) -> Result<(), DomainError> {
        Ok(())
    }
    async fn read_part(
        &self,
        _scope: ProjectScope<'_>,
        _record: Uuid,
        _purpose: MaterialPurpose,
    ) -> Result<String, DomainError> {
        Ok(String::new())
    }
    async fn erase_records(
        &self,
        _scope: ProjectScope<'_>,
        records: &[Uuid],
    ) -> Result<usize, DomainError> {
        {
            let mut guard = self
                .erased_records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.extend_from_slice(records);
        }
        Ok(records.len())
    }
}

async fn assert_bulk_transfer_guards(
    client: &Client,
    base: &str,
    alice: Uuid,
    bob: Uuid,
    outsider: Uuid,
    project_id: Uuid,
) {
    let url = format!("{base}/api/projects/succession-transfers/bulk");
    let no_step = browser_gateway::admitted_with_step_up(client.post(&url), alice, None)
        .json(&json!({ "project_ids": [project_id], "nominee_user_id": bob, "nominee_issuer": PLATFORM_ISSUER }))
        .send()
        .await
        .expect("bulk no step-up");
    assert_eq!(no_step.status(), StatusCode::FORBIDDEN);

    let foreign = client
        .post(&url)
        .browser_session(browser_subject(outsider))
        .json(&json!({ "project_ids": [project_id], "nominee_user_id": bob, "nominee_issuer": PLATFORM_ISSUER }))
        .send()
        .await
        .expect("outsider bulk");
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);

    let nonexistent = client
        .post(&url)
        .browser_session(browser_subject(alice))
        .json(&json!({ "project_ids": [Uuid::new_v4()], "nominee_user_id": bob, "nominee_issuer": PLATFORM_ISSUER }))
        .send()
        .await
        .expect("nonexistent project bulk");
    assert_eq!(nonexistent.status(), StatusCode::FORBIDDEN);
}

async fn assert_bulk_transfer_and_accept(
    client: &Client,
    base: &str,
    alice: Uuid,
    bob: Uuid,
    p1: Uuid,
    p2: Uuid,
) {
    let bulk: Value = client
        .post(format!("{base}/api/projects/succession-transfers/bulk"))
        .browser_session(browser_subject(alice))
        .json(&json!({
            "project_ids": [p1, p2],
            "nominee_user_id": bob,
            "nominee_issuer": PLATFORM_ISSUER
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bulk["created_transfers"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        bulk["skipped_already_pending_project_ids"][0],
        p1.to_string()
    );

    let tr_id = Uuid::parse_str(
        bulk["created_transfers"][0]["transfer_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let acc = client
        .post(format!("{base}/api/succession-transfers/{tr_id}/accept"))
        .browser_session(browser_subject(bob))
        .send()
        .await
        .unwrap();
    assert_eq!(acc.status(), StatusCode::OK);
    let cancel = client
        .post(format!(
            "{base}/api/projects/{p2}/succession-transfers/{tr_id}/cancel"
        ))
        .browser_session(browser_subject(alice))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel.status(), StatusCode::CONFLICT);
}

#[tokio::test]
#[serial]
async fn project_responsibilities_org_inheritance_and_bulk_succession_transfers() {
    let dir = Arc::new(FakeOrgDirectory::default());
    let (fixture, base, client, openfga, _) = setup_with_peers(ManifestoOutboundOverrides {
        directory: Some(dir.clone()),
        custody: None,
    })
    .await
    .expect("setup Manifesto");
    let db = fixture.db();
    let (alice, bob, outsider, org_id) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    dir.set_admins(
        org_id,
        vec![OrgAdminCandidate {
            user_id: bob,
            issuer: PLATFORM_ISSUER.to_owned(),
            display_label: Some("Bob Org Admin".to_owned()),
            is_organization_admin: true,
        }],
    );

    let (p1, _) = DbFixtures::create_project_with_owner(&db, alice)
        .await
        .expect("p1");
    let (p2, _) = DbFixtures::create_project_with_owner(&db, alice)
        .await
        .expect("p2");
    let org_proj = DbFixtures::project()
        .organization(org_id, alice)
        .protected(Uuid::new_v4())
        .commit(db.clone())
        .await
        .unwrap();
    DbFixtures::member()
        .direct(org_proj.id(), alice, alice)
        .with_permission("admin")
        .commit(db.clone())
        .await
        .unwrap();
    for pid in [p1.id(), p2.id()] {
        openfga
            .allow(
                platform_subject(alice),
                Permission::Owner,
                ResourceRef::new("project", pid),
            )
            .await
            .unwrap();
    }

    let rjson: Value = client
        .get(format!("{base}/api/me/responsibilities"))
        .browser_session(browser_subject(alice))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rjson["blocking_count"], 2);
    let org_entry = rjson["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["project_id"] == org_proj.id().to_string())
        .unwrap();
    assert_eq!(org_entry["blocking"], false);
    assert_eq!(org_entry["covered_by_org_inheritance"], true);

    let first = client
        .post(format!(
            "{base}/api/projects/{}/succession-transfers",
            p1.id()
        ))
        .browser_session(browser_subject(alice))
        .json(&json!({ "nominee_user_id": bob, "nominee_issuer": PLATFORM_ISSUER }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);

    assert_bulk_transfer_guards(&client, &base, alice, bob, outsider, p2.id()).await;
    assert_bulk_transfer_and_accept(&client, &base, alice, bob, p1.id(), p2.id()).await;
}

async fn seed_org_archive_projects(
    db: &Arc<sea_orm::DatabaseConnection>,
    openfga: &common::TestOpenFga,
    admin: Uuid,
    org_id: Uuid,
) -> (Uuid, Uuid, Uuid) {
    let p_org_1 = DbFixtures::project()
        .organization(org_id, admin)
        .protected(Uuid::new_v4())
        .commit(db.clone())
        .await
        .unwrap();
    let p_org_2 = DbFixtures::project()
        .organization(org_id, admin)
        .protected(Uuid::new_v4())
        .commit(db.clone())
        .await
        .unwrap();
    let p_ind = DbFixtures::project()
        .organization(org_id, admin)
        .protected(Uuid::new_v4())
        .archived()
        .commit(db.clone())
        .await
        .unwrap();
    let p_pub = DbFixtures::project()
        .personal(admin)
        .public()
        .archived()
        .commit(db.clone())
        .await
        .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE projects SET archive_reason = 'independent' WHERE id = $1",
        [p_ind.id().into()],
    ))
    .await
    .unwrap();
    for pid in [p_org_1.id(), p_org_2.id(), p_ind.id(), p_pub.id()] {
        openfga
            .allow(
                platform_subject(admin),
                Permission::Admin,
                ResourceRef::new("project", pid),
            )
            .await
            .unwrap();
    }
    for perm in [Permission::Admin, Permission::Read] {
        openfga
            .allow(
                platform_subject(admin),
                perm,
                ResourceRef::new("organization", org_id),
            )
            .await
            .unwrap();
    }
    (p_org_1.id(), p_ind.id(), p_pub.id())
}

#[tokio::test]
#[serial]
async fn org_archive_cascade_and_selective_or_bulk_unarchive_with_public_step_up() {
    let dir = Arc::new(FakeOrgDirectory::default());
    let (fixture, base, client, openfga, _) = setup_with_peers(ManifestoOutboundOverrides {
        directory: Some(dir.clone()),
        custody: None,
    })
    .await
    .expect("setup Manifesto");
    let db = fixture.db();
    let (admin, viewer, org_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let (p_org_1, p_ind, p_pub) = seed_org_archive_projects(&db, &openfga, admin, org_id).await;
    openfga
        .allow(
            platform_subject(viewer),
            Permission::Read,
            ResourceRef::new("organization", org_id),
        )
        .await
        .unwrap();

    let disabled = fixture
        .app()
        .project_lifecycle()
        .archive_organization_projects(org_id, admin, PLATFORM_ISSUER)
        .await
        .unwrap();
    assert_eq!(disabled.len(), 2);

    let viewer_list = client
        .get(format!(
            "{base}/api/organizations/{org_id}/archived-projects"
        ))
        .browser_session(browser_subject(viewer))
        .send()
        .await
        .unwrap();
    assert_eq!(viewer_list.status(), StatusCode::FORBIDDEN);
    let admin_list: Value = client
        .get(format!(
            "{base}/api/organizations/{org_id}/archived-projects"
        ))
        .browser_session(browser_subject(admin))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(admin_list["projects"].as_array().map(Vec::len), Some(3));

    dir.set_archived(org_id, true);
    let blocked = client
        .post(format!("{base}/api/projects/{p_org_1}/unarchive"))
        .browser_session(browser_subject(admin))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    dir.set_archived(org_id, false);

    let no_step = browser_gateway::admitted_with_step_up(
        client.post(format!("{base}/api/projects/{p_pub}/unarchive")),
        admin,
        None,
    )
    .send()
    .await
    .unwrap();
    assert_eq!(no_step.status(), StatusCode::FORBIDDEN);

    let bulk: Value = client
        .post(format!(
            "{base}/api/organizations/{org_id}/projects/unarchive"
        ))
        .browser_session(browser_subject(admin))
        .json(&json!({ "mode": "all_eligible", "project_ids": [] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        bulk["unarchived_project_ids"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(
        bulk["skipped_independent_project_ids"][0],
        p_ind.to_string()
    );
}

async fn seed_erasure_contributions(
    client: &Client,
    base: &str,
    pid: Uuid,
    alice: Uuid,
    bob: Uuid,
) -> (Value, Value, Value, Value, Value) {
    let url = format!("{base}/api/projects/{pid}/contributions");
    let msg: Value = client
        .post(&url)
        .browser_session(browser_subject(alice))
        .json(&json!({
            "kind": "message",
            "author_display_label": "Alice",
            "title": "Sensitive message subject",
            "body": "Private message content",
            "attachments": [{
                "file_name": "secret.txt",
                "content_type": "text/plain",
                "content_base64": STANDARD.encode(b"sensitive bytes")
            }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msg_id = Uuid::parse_str(msg["id"].as_str().unwrap()).unwrap();
    let reply: Value = client
        .post(&url)
        .browser_session(browser_subject(bob))
        .json(&json!({ "kind": "message", "parent_id": msg_id, "author_display_label": "Bob", "body": "Thread reply stays intact" }))
        .send().await.unwrap().json().await.unwrap();
    let solo: Value = client
        .post(&url)
        .browser_session(browser_subject(alice))
        .json(&json!({ "kind": "draft", "body": "Solo unpublished draft" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let co_draft: Value = client
        .post(&url)
        .browser_session(browser_subject(alice))
        .json(&json!({ "kind": "draft", "co_author_user_ids": [bob], "body": "Shared draft verbatim" }))
        .send().await.unwrap().json().await.unwrap();
    let prop: Value = client
        .post(&url)
        .browser_session(browser_subject(alice))
        .json(&json!({ "kind": "proposal", "body": "Incorporated spec text" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let prop_id = Uuid::parse_str(prop["id"].as_str().unwrap()).unwrap();
    let inc = client
        .post(format!("{url}/{prop_id}/incorporate"))
        .browser_session(browser_subject(bob))
        .send()
        .await
        .unwrap();
    assert_eq!(inc.status(), StatusCode::OK);
    (msg, reply, solo, co_draft, prop)
}

#[tokio::test]
#[serial]
async fn story_016_contributions_erasure_matrix_and_private_custody_purge() {
    let custody = Arc::new(FakeProjectCustody::default());
    let (fixture, base, client, openfga, _) = setup_with_peers(ManifestoOutboundOverrides {
        directory: None,
        custody: Some(custody.clone()),
    })
    .await
    .expect("setup Manifesto");
    let db = fixture.db();
    let (alice, bob, org_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let project = DbFixtures::project()
        .organization(org_id, alice)
        .protected(Uuid::new_v4())
        .commit(db.clone())
        .await
        .unwrap();
    DbFixtures::member()
        .direct(project.id(), alice, alice)
        .commit(db.clone())
        .await
        .unwrap();
    let pid = project.id();
    for uid in [alice, bob] {
        for perm in [Permission::Read, Permission::Write] {
            openfga
                .allow(
                    platform_subject(uid),
                    perm,
                    ResourceRef::new("project", pid),
                )
                .await
                .unwrap();
        }
    }

    let (msg, reply, solo, co_draft, prop) =
        seed_erasure_contributions(&client, &base, pid, alice, bob).await;
    let record_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO manifesto_private_material_authors (record_id, organization_id, project_id, revision, kind, author_user_id, author_issuer) VALUES ($1, $2, $3, 0, 'message', $4, $5)",
        [record_id.into(), org_id.into(), pid.into(), alice.into(), PLATFORM_ISSUER.into()],
    ))
    .await
    .unwrap();

    fixture
        .app()
        .project_lifecycle()
        .apply_account_erasure(alice, PLATFORM_ISSUER)
        .await
        .unwrap();
    assert_eq!(custody.erased(), vec![record_id]);

    let listed: Value = client
        .get(format!("{base}/api/projects/{pid}/contributions"))
        .browser_session(browser_subject(bob))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = listed["contributions"].as_array().unwrap();
    assert!(items.iter().all(|c| c["id"] != solo["id"]));

    let msg_after = items.iter().find(|c| c["id"] == msg["id"]).unwrap();
    assert_eq!(msg_after["deleted_placeholder"], true);
    assert_eq!(msg_after["body"], "Deleted message");
    assert!(msg_after["title"].is_null());
    assert!(msg_after["author_user_id"].is_null());
    assert_eq!(msg_after["attachments"].as_array().map(Vec::len), Some(0));

    let reply_after = items.iter().find(|c| c["id"] == reply["id"]).unwrap();
    assert_eq!(reply_after["parent_id"], msg["id"]);
    assert_eq!(reply_after["body"], "Thread reply stays intact");

    for retained in [&co_draft, &prop] {
        let row = items.iter().find(|c| c["id"] == retained["id"]).unwrap();
        assert_eq!(row["body"], retained["body"]);
        assert_eq!(row["author_display_label"], "Deleted account");
        assert_eq!(row["anonymized"], false);
        assert!(row["author_user_id"].is_null());
    }
}

async fn connect_manifesto_app_rls_db(
    admin_db: &sea_orm::DatabaseConnection,
    base_url: &str,
) -> (
    rustycog::db::DbConnectionPool,
    Arc<sea_orm::DatabaseConnection>,
) {
    use manifesto_migration::{Migrator, MigratorTrait, SchemaManager};

    let cred = format!("rls_{}", Uuid::new_v4().simple());
    admin_db
        .execute_unprepared(&format!(
            "DO $$ BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_app') THEN
                    CREATE ROLE manifesto_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
                END IF;
                ALTER ROLE manifesto_app WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS PASSWORD '{cred}';
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'manifesto_rls_lookup') THEN
                    CREATE ROLE manifesto_rls_lookup NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE BYPASSRLS;
                END IF;
                ALTER ROLE manifesto_rls_lookup NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE BYPASSRLS;
            END $$;"
        ))
        .await
        .expect("provision roles");
    for name in [
        "m20261226_000001_tenant_rls_policies",
        "m20261229_000001_lifecycle_archival_transfers_and_contributions",
    ] {
        let m = Migrator::migrations()
            .into_iter()
            .find(|m| m.name() == name)
            .expect("migration");
        m.up(&SchemaManager::new(admin_db))
            .await
            .expect("apply RLS grants");
    }
    admin_db
        .execute_unprepared(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE public.rustycog_outbox_events TO manifesto_app;",
        )
        .await
        .expect("outbox grant");
    let mut parsed = reqwest::Url::parse(base_url).expect("parse url");
    parsed.set_username("manifesto_app").expect("user");
    parsed.set_password(Some(&cred)).expect("pass");
    let pool = rustycog::db::DbConnectionPool::new_from_url(parsed.as_str(), vec![])
        .await
        .expect("connect manifesto_app");
    let conn = pool.get_write_connection();
    (pool, conn)
}

async fn assert_manifesto_outbox_nominee_scrub(
    db: &sea_orm::DatabaseConnection,
    repo: &manifesto_infra::repository::account_lifecycle::PostgresProjectLifecycleRepository,
    pid: Uuid,
    nominee: Uuid,
) {
    use manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository;

    db.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "UPDATE public.rustycog_outbox_events
         SET status = 'published', updated_at = NOW()
         WHERE event_type = 'project_succession_transfer_invited'"
            .to_owned(),
    ))
    .await
    .unwrap();
    let pending_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO public.rustycog_outbox_events
            (id, event_id, event_type, aggregate_id, version, occurred_at,
             payload_json, metadata_json, status, attempts, next_attempt_at, created_at, updated_at)
         VALUES ($1, $2, 'project_succession_transfer_invited', $3, 1, NOW(),
                 jsonb_build_object('event_type', 'project_succession_transfer_invited', 'data', jsonb_build_object('nominee_user_id', $4::text)),
                 '{}'::jsonb, 'pending', 0, NOW(), NOW(), NOW())",
        [
            pending_id.into(),
            Uuid::new_v4().into(),
            pid.into(),
            nominee.to_string().into(),
        ],
    ))
    .await
    .unwrap();
    repo.apply_account_erasure(nominee, PLATFORM_ISSUER)
        .await
        .expect("manifesto_app erasure");
    let pub_left: i64 = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS cnt FROM public.rustycog_outbox_events
             WHERE event_type = 'project_succession_transfer_invited' AND status = 'published'"
                .to_owned(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    let pend_left: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS cnt FROM public.rustycog_outbox_events WHERE id = $1",
            [pending_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    assert_eq!((pub_left, pend_left), (0, 1));
}

async fn assert_manifesto_archiver_erasure(
    fixture: &common::ManifestoServerFixture,
    app_repo: &manifesto_infra::repository::account_lifecycle::PostgresProjectLifecycleRepository,
    org_id: Uuid,
    pid: Uuid,
    archiver: Uuid,
) {
    use manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository;

    // S-14: private org project archived by non-member/non-creator org admin `archiver`.
    fixture
        .app()
        .project_lifecycle()
        .archive_organization_projects(org_id, archiver, PLATFORM_ISSUER)
        .await
        .unwrap();
    app_repo
        .apply_account_erasure(archiver, PLATFORM_ISSUER)
        .await
        .expect("erase archiver under manifesto_app NOBYPASSRLS");
    let archived_by: Option<Uuid> = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT archived_by_user_id FROM projects WHERE id = $1",
            [pid.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "archived_by_user_id")
        .unwrap();
    assert!(
        archived_by.is_none(),
        "S-14: manifesto_app NOBYPASSRLS must scrub archived_by_user_id via list_archived_by_project_ids"
    );
}

#[tokio::test]
#[serial]
async fn manifesto_app_nobypassrls_erasure_scrubs_attachments_outbox_and_archived_by() {
    use manifesto_infra::repository::account_lifecycle::PostgresProjectLifecycleRepository;

    let (fixture, base, client, openfga, _) =
        setup_with_peers(ManifestoOutboundOverrides::default())
            .await
            .expect("setup");
    let db = fixture.db();
    let database = fixture.database.as_ref().expect("database");
    let (_pool, app_db) = connect_manifesto_app_rls_db(db.as_ref(), &database.database_url).await;
    let app_repo = PostgresProjectLifecycleRepository::new(app_db, None);
    let (alice, bob, archiver, org_id) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let proj = DbFixtures::project()
        .organization(org_id, bob)
        .protected(Uuid::new_v4())
        .private()
        .commit(db.clone())
        .await
        .unwrap();
    let pid = proj.id();
    DbFixtures::member()
        .owner(pid, bob)
        .commit(db.clone())
        .await
        .unwrap();
    for (uid, perm) in [
        (alice, Permission::Write),
        (bob, Permission::Owner),
        (bob, Permission::Read),
    ] {
        openfga
            .allow(
                platform_subject(uid),
                perm,
                ResourceRef::new("project", pid),
            )
            .await
            .unwrap();
    }
    let draft: Value = client
        .post(format!("{base}/api/projects/{pid}/contributions"))
        .browser_session(browser_subject(alice))
        .json(&json!({
            "kind": "draft",
            "co_author_user_ids": [bob],
            "body": "Shared draft with attachment",
            "attachments": [{
                "file_name": "notes.txt",
                "content_type": "text/plain",
                "content_base64": STANDARD.encode(b"retained notes")
            }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let att_id = Uuid::parse_str(draft["attachments"][0]["id"].as_str().unwrap()).unwrap();
    let tr = client
        .post(format!("{base}/api/projects/{pid}/succession-transfers"))
        .browser_session(browser_subject(bob))
        .json(&json!({
            "nominee_user_id": alice,
            "nominee_issuer": PLATFORM_ISSUER,
            "nominee_email": "alice.nominee@example.test"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(tr.status(), StatusCode::CREATED);
    assert_manifesto_outbox_nominee_scrub(db.as_ref(), &app_repo, pid, alice).await;
    let att_author: Option<Uuid> = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT author_user_id FROM project_contribution_attachments WHERE id = $1",
            [att_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "author_user_id")
        .unwrap();
    assert!(att_author.is_none(), "S-12: scrub retained attachment");
    assert_manifesto_archiver_erasure(&fixture, &app_repo, org_id, pid, archiver).await;
}

#[tokio::test]
#[serial]
async fn project_incoming_pending_lists_and_decline_lifecycle_work_end_to_end() {
    use manifesto_domain::port::repository::account_lifecycle::ProjectLifecycleRepository as _;
    use manifesto_infra::repository::account_lifecycle::PostgresProjectLifecycleRepository;

    let (fixture, base, client, openfga, _) =
        setup_with_peers(ManifestoOutboundOverrides::default())
            .await
            .expect("setup");
    let db = fixture.db();
    let (owner, nominee) = (Uuid::new_v4(), Uuid::new_v4());
    let (proj, _) = DbFixtures::create_project_with_owner(&db, owner)
        .await
        .expect("project");
    openfga
        .allow(
            platform_subject(owner),
            Permission::Owner,
            ResourceRef::new("project", proj.id()),
        )
        .await
        .unwrap();

    let created = client
        .post(format!(
            "{base}/api/projects/{}/succession-transfers",
            proj.id()
        ))
        .browser_session(browser_subject(owner))
        .json(&json!({
            "nominee_user_id": nominee,
            "nominee_issuer": PLATFORM_ISSUER
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let tid = Uuid::parse_str(
        created.json::<Value>().await.unwrap()["transfer_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    let incoming: Value = client
        .get(format!("{base}/api/me/succession-transfers"))
        .browser_session(browser_subject(nominee))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(incoming["transfers"].as_array().unwrap().len(), 1);

    let repo = PostgresProjectLifecycleRepository::new(db.clone(), None);
    assert_eq!(
        repo.list_pending_transfers_by_initiator(owner, PLATFORM_ISSUER)
            .await
            .unwrap()
            .len(),
        1
    );

    let declined = client
        .post(format!("{base}/api/succession-transfers/{tid}/decline"))
        .browser_session(browser_subject(nominee))
        .send()
        .await
        .unwrap();
    assert_eq!(declined.status(), StatusCode::OK);

    let decline_again = client
        .post(format!("{base}/api/succession-transfers/{tid}/decline"))
        .browser_session(browser_subject(nominee))
        .send()
        .await
        .unwrap();
    assert_eq!(decline_again.status(), StatusCode::CONFLICT);
}
