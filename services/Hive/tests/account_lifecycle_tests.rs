//! PostgreSQL + `OpenFGA` integration tests for Hive organization archival and 14-day succession transfers (STORY-015 / STORY-017 / STORY-018 / ADR 0425).

mod common;

use async_trait::async_trait;
use axum::Router;
use common::{
    browser_gateway, browser_subject, fixture_builder, fixtures::db::DbFixtures,
    BrowserRequest as _, HiveTestDescriptor, HiveTestFixture, Permission, ResourceRef, TestOpenFga,
    PLATFORM_ISSUER,
};
use hive_configuration::AppConfig;
use hive_domain::port::account_lifecycle::{ManifestoOrgArchiveClient, OrgLifecycleError};
use hive_http::SERVICE_PREFIX;
use hive_setup::{app::Application, HiveOutboundOverrides};
use reqwest::{Client, StatusCode};
use rustycog::http::OwnedHttpServer;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use uuid::Uuid;

#[derive(Default)]
struct FakeManifestoCascade {
    fail_unavailable: AtomicBool,
    disabled_ids: Mutex<Vec<Uuid>>,
    calls: Mutex<Vec<Uuid>>,
}

impl FakeManifestoCascade {
    fn set_unavailable(&self, value: bool) {
        self.fail_unavailable.store(value, Ordering::SeqCst);
    }

    fn set_disabled_ids(&self, ids: Vec<Uuid>) {
        *self
            .disabled_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ids;
    }

    fn called_orgs(&self) -> Vec<Uuid> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ManifestoOrgArchiveClient for FakeManifestoCascade {
    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        _actor_user_id: Uuid,
        _actor_issuer: &str,
    ) -> Result<Vec<Uuid>, OrgLifecycleError> {
        if self.fail_unavailable.load(Ordering::SeqCst) {
            return Err(OrgLifecycleError::CascadeUnavailable);
        }
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(organization_id);
        Ok(self
            .disabled_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }
}

struct HiveLifecycleHarness {
    fixture: HiveTestFixture,
    _server: OwnedHttpServer,
    app: Arc<Application>,
    base: String,
    client: Client,
    openfga: TestOpenFga,
    cascade: Arc<FakeManifestoCascade>,
}

async fn setup_hive_lifecycle_harness() -> HiveLifecycleHarness {
    let fixture = HiveTestFixture::new(Arc::new(HiveTestDescriptor))
        .await
        .expect("start Hive fixture");
    let openfga = fixture.openfga().clone();
    let mut config = rustycog::config::load_config_fresh::<AppConfig>().expect("load Hive config");
    browser_gateway::configure(&mut config.auth).expect("configure gateway");
    config.openfga.cache_ttl_seconds = Some(0);
    config.delivery_public_key = Some(delivery_envelope::fixture_key().public_key().to_base64());

    let cascade = Arc::new(FakeManifestoCascade::default());
    let app = Arc::new(
        fixture_builder(config)
            .with_outbound(HiveOutboundOverrides {
                verified_address: Some(Arc::new(common::invitation::Addresses)),
                manifesto_archive: Some(cascade.clone()),
                ..Default::default()
            })
            .build_recording_only()
            .await
            .expect("build Hive app"),
    );
    let (server, base, client) = browser_gateway::start(
        Router::new().nest(SERVICE_PREFIX, app.router()),
        SERVICE_PREFIX,
    )
    .await
    .expect("start Hive browser gateway");
    HiveLifecycleHarness {
        fixture,
        _server: server,
        app,
        base,
        client,
        openfga,
        cascade,
    }
}

async fn assert_org_transfer_abuse_guards(
    h: &HiveLifecycleHarness,
    org_id: Uuid,
    owner: Uuid,
    nominee: Uuid,
    outsider: Uuid,
) {
    let url = format!("{}/api/organizations/{org_id}/succession-transfers", h.base);
    let no_step_up = browser_gateway::admitted_with_step_up(h.client.post(&url), owner, None)
        .json(&json!({
            "nominee_user_id": nominee,
            "nominee_issuer": PLATFORM_ISSUER,
            "target_role": "owner"
        }))
        .send()
        .await
        .expect("transfer no step-up");
    assert_eq!(no_step_up.status(), StatusCode::FORBIDDEN);

    let foreign = h
        .client
        .post(&url)
        .browser_as(outsider)
        .json(&json!({
            "nominee_user_id": outsider,
            "nominee_issuer": PLATFORM_ISSUER,
            "target_role": "owner"
        }))
        .send()
        .await
        .expect("foreign transfer");
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
}

async fn assert_post_erasure_accept_and_late_cancel(
    h: &HiveLifecycleHarness,
    org_id: Uuid,
    transfer_id: Uuid,
    owner: Uuid,
    nominee: Uuid,
    outsider: Uuid,
) {
    let stolen = h
        .client
        .post(format!(
            "{}/api/succession-transfers/{transfer_id}/accept",
            h.base
        ))
        .browser_as(outsider)
        .send()
        .await
        .expect("outsider accept");
    assert!(matches!(
        stolen.status(),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ));

    h.app
        .account_lifecycle()
        .apply_account_erasure(owner, PLATFORM_ISSUER)
        .await
        .expect("apply initiator erasure");

    let accepted = h
        .client
        .post(format!(
            "{}/api/succession-transfers/{transfer_id}/accept",
            h.base
        ))
        .browser_as(nominee)
        .send()
        .await
        .expect("nominee accept after erasure");
    assert_eq!(accepted.status(), StatusCode::OK);

    let late_cancel = h
        .client
        .post(format!(
            "{}/api/organizations/{org_id}/succession-transfers/{transfer_id}/cancel",
            h.base
        ))
        .browser_as(owner)
        .send()
        .await
        .expect("late cancel");
    assert_eq!(late_cancel.status(), StatusCode::CONFLICT);
}

#[tokio::test]
#[serial]
async fn org_responsibilities_14day_transfer_abuse_cases_and_post_erasure_accept() {
    let h = setup_hive_lifecycle_harness().await;
    let db = h.fixture.db();
    let owner = Uuid::new_v4();
    let nominee = Uuid::new_v4();
    let outsider = Uuid::new_v4();

    let org = DbFixtures::create_org(
        db.as_ref(),
        owner,
        HashMap::from([
            (owner.to_string(), "owner".to_owned()),
            (nominee.to_string(), "read".to_owned()),
        ]),
    )
    .await
    .expect("seed org");
    h.openfga
        .allow(
            browser_subject(owner),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant org admin");

    let resp = h
        .client
        .get(format!("{}/api/me/responsibilities", h.base))
        .browser_as(owner)
        .send()
        .await
        .expect("get responsibilities");
    assert_eq!(resp.status(), StatusCode::OK);
    let rjson: Value = resp.json().await.expect("resp json");
    assert_eq!(rjson["blocking_count"], 1);

    assert_org_transfer_abuse_guards(&h, org.id, owner, nominee, outsider).await;

    let created = h
        .client
        .post(format!(
            "{}/api/organizations/{}/succession-transfers",
            h.base, org.id
        ))
        .browser_as(owner)
        .json(&json!({
            "nominee_user_id": nominee,
            "nominee_issuer": PLATFORM_ISSUER,
            "nominee_email": "nominee@example.test",
            "target_role": "owner"
        }))
        .send()
        .await
        .expect("create transfer");
    assert_eq!(created.status(), StatusCode::CREATED);
    let cjson: Value = created.json().await.expect("created json");
    let transfer_id = Uuid::parse_str(cjson["transfer_id"].as_str().unwrap()).unwrap();

    assert_post_erasure_accept_and_late_cancel(&h, org.id, transfer_id, owner, nominee, outsider)
        .await;
}

#[tokio::test]
#[serial]
async fn org_archive_fails_closed_on_cascade_outage_and_unarchive_keeps_projects_archived() {
    let h = setup_hive_lifecycle_harness().await;
    let db = h.fixture.db();
    let owner = Uuid::new_v4();
    let org = DbFixtures::create_org_with_owner(db.as_ref(), owner)
        .await
        .expect("seed org");
    h.openfga
        .allow(
            browser_subject(owner),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant admin");

    let archive_url = format!("{}/api/organizations/{}/archive", h.base, org.id);
    let no_step_up =
        browser_gateway::admitted_with_step_up(h.client.post(&archive_url), owner, None)
            .send()
            .await
            .expect("archive no step-up");
    assert_eq!(no_step_up.status(), StatusCode::FORBIDDEN);

    h.cascade.set_unavailable(true);
    let failed = h
        .client
        .post(&archive_url)
        .browser_as(owner)
        .send()
        .await
        .expect("cascade down");
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
    let still_active = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT archived_at IS NOT NULL AS archived FROM organizations WHERE id = $1",
            [org.id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<bool>("", "archived")
        .unwrap();
    assert!(!still_active);

    let cascaded_project = Uuid::new_v4();
    h.cascade.set_unavailable(false);
    h.cascade.set_disabled_ids(vec![cascaded_project]);
    let archived = h
        .client
        .post(&archive_url)
        .browser_as(owner)
        .send()
        .await
        .expect("archive ok");
    assert_eq!(archived.status(), StatusCode::OK);
    let ajson: Value = archived.json().await.expect("archive json");
    assert_eq!(
        ajson["disabled_project_ids"][0],
        cascaded_project.to_string()
    );
    assert_eq!(h.cascade.called_orgs(), vec![org.id]);

    let unarchived = h
        .client
        .post(format!("{}/api/organizations/{}/unarchive", h.base, org.id))
        .browser_as(owner)
        .send()
        .await
        .expect("unarchive ok");
    assert_eq!(unarchived.status(), StatusCode::OK);
    let ujson: Value = unarchived.json().await.expect("unarchive json");
    assert_eq!(ujson["archived"], false);
    assert_eq!(ujson["projects_reopened_automatically"], false);
}

async fn assert_hive_outbox_nominee_scrub(
    h: &HiveLifecycleHarness,
    db: &sea_orm::DatabaseConnection,
    org_id: Uuid,
    nominee: Uuid,
) {
    // S-13: mark real recorded invitation outbox row published and add a second pending row.
    db.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "UPDATE public.rustycog_outbox_events
         SET status = 'published', updated_at = NOW()
         WHERE event_type = 'organization_succession_transfer_invited'"
            .to_owned(),
    ))
    .await
    .unwrap();
    let pending_outbox_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO public.rustycog_outbox_events
            (id, event_id, event_type, aggregate_id, version, occurred_at,
             payload_json, metadata_json, status, attempts, next_attempt_at, created_at, updated_at)
         VALUES ($1, $2, 'organization_succession_transfer_invited', $3, 1, NOW(),
                 jsonb_build_object('event_type', 'organization_succession_transfer_invited', 'data', jsonb_build_object('nominee_user_id', $4::text)),
                 '{}'::jsonb, 'pending', 0, NOW(), NOW(), NOW())",
        [
            pending_outbox_id.into(),
            Uuid::new_v4().into(),
            org_id.into(),
            nominee.to_string().into(),
        ],
    ))
    .await
    .unwrap();

    h.app
        .account_lifecycle()
        .apply_account_erasure(nominee, PLATFORM_ISSUER)
        .await
        .expect("erase nominee");

    let pub_left: i64 = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS cnt FROM public.rustycog_outbox_events
             WHERE event_type = 'organization_succession_transfer_invited' AND status = 'published'"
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
            [pending_outbox_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    assert_eq!((pub_left, pend_left), (0, 1));
}

#[tokio::test]
#[serial]
async fn org_admin_transfer_accept_persists_created_at_and_erasure_scrubs_nominee_email() {
    let h = setup_hive_lifecycle_harness().await;
    let db = h.fixture.db();
    let owner = Uuid::new_v4();
    let nominee = Uuid::new_v4();
    let org = DbFixtures::create_org(
        db.as_ref(),
        owner,
        HashMap::from([
            (owner.to_string(), "owner".to_owned()),
            (nominee.to_string(), "read".to_owned()),
        ]),
    )
    .await
    .expect("seed org");
    h.openfga
        .allow(
            browser_subject(owner),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant admin");

    let created = h
        .client
        .post(format!(
            "{}/api/organizations/{}/succession-transfers",
            h.base, org.id
        ))
        .browser_as(owner)
        .json(&json!({
            "nominee_user_id": nominee,
            "nominee_issuer": PLATFORM_ISSUER,
            "nominee_email": "admin.nominee@example.test",
            "target_role": "admin"
        }))
        .send()
        .await
        .expect("create admin transfer");
    assert_eq!(created.status(), StatusCode::CREATED);
    let cjson: Value = created.json().await.expect("created json");
    let transfer_id = Uuid::parse_str(cjson["transfer_id"].as_str().unwrap()).unwrap();

    // Proves C-2 fix (organization_member_role_permissions.created_at) on real Postgres!
    let accepted = h
        .client
        .post(format!(
            "{}/api/succession-transfers/{transfer_id}/accept",
            h.base
        ))
        .browser_as(nominee)
        .send()
        .await
        .expect("accept admin transfer");
    assert_eq!(accepted.status(), StatusCode::OK);

    assert_hive_outbox_nominee_scrub(&h, db.as_ref(), org.id, nominee).await;
    let email_after = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT nominee_email FROM organization_succession_transfers WHERE id = $1",
            [transfer_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<Option<String>>("", "nominee_email")
        .unwrap();
    assert!(email_after.is_none());
}

#[tokio::test]
#[serial]
async fn org_incoming_pending_lists_decline_and_directory_queries_work_end_to_end() {
    use hive_domain::port::account_lifecycle::OrganizationLifecycleRepository as _;
    use hive_infra::repository::account_lifecycle::PostgresOrganizationLifecycleRepository;

    let h = setup_hive_lifecycle_harness().await;
    let db = h.fixture.db();
    let owner = Uuid::new_v4();
    let nominee = Uuid::new_v4();
    let org = DbFixtures::create_org(
        db.as_ref(),
        owner,
        HashMap::from([
            (owner.to_string(), "owner".to_owned()),
            (nominee.to_string(), "admin".to_owned()),
        ]),
    )
    .await
    .expect("seed org");
    h.openfga
        .allow(
            browser_subject(owner),
            Permission::Admin,
            ResourceRef::new("organization", org.id),
        )
        .await
        .expect("grant admin");

    let created = h
        .client
        .post(format!(
            "{}/api/organizations/{}/succession-transfers",
            h.base, org.id
        ))
        .browser_as(owner)
        .json(&json!({
            "nominee_user_id": nominee,
            "nominee_issuer": PLATFORM_ISSUER,
            "target_role": "owner"
        }))
        .send()
        .await
        .expect("create transfer");
    assert_eq!(created.status(), StatusCode::CREATED);
    let tid = Uuid::parse_str(
        created.json::<Value>().await.unwrap()["transfer_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    let incoming: Value = h
        .client
        .get(format!("{}/api/me/succession-transfers", h.base))
        .browser_as(nominee)
        .send()
        .await
        .expect("incoming")
        .json()
        .await
        .unwrap();
    assert_eq!(incoming["transfers"].as_array().unwrap().len(), 1);

    let repo = PostgresOrganizationLifecycleRepository::new(db.clone(), None);
    assert_eq!(
        repo.list_pending_transfers_by_initiator(owner, PLATFORM_ISSUER)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(!repo.is_organization_archived(org.id).await.unwrap());
    let admins = repo.list_active_admins(org.id).await.unwrap();
    assert!(admins.iter().any(|a| a.user_id == nominee));

    let declined = h
        .client
        .post(format!("{}/api/succession-transfers/{tid}/decline", h.base))
        .browser_as(nominee)
        .send()
        .await
        .expect("decline");
    assert_eq!(declined.status(), StatusCode::OK);

    let decline_again = h
        .client
        .post(format!("{}/api/succession-transfers/{tid}/decline", h.base))
        .browser_as(nominee)
        .send()
        .await
        .expect("decline again");
    assert_eq!(decline_again.status(), StatusCode::CONFLICT);
}
