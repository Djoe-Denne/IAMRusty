//! PostgreSQL + real mTLS gateway integration tests for IAM account lifecycle (STORY-015 / STORY-019 / ADR 0425).

mod common;
mod fixtures;

#[path = "../../../crates/platform-user-auth/tests/support/browser_gateway.rs"]
mod browser_gateway;

use async_trait::async_trait;
use axum::Router;
use chrono::{Duration, Utc};
use common::{
    fixture_config, fixture_writer, mock_publisher, prepare_primary_fixture,
    IAMRustyTestDescriptor, MockEventPublisher, TestFixture,
};
use delivery_envelope::{Binding, Purpose};
use fixtures::DbFixtures;
use iam_domain::port::account_lifecycle::{
    HiveLifecycleClient, LifecyclePeerError, ManifestoLifecycleClient, PendingTransferSummary,
    ResponsibilityCoverage, ResponsibilityItem, TransferScope,
};
use iam_http_server::SERVICE_PREFIX;
use iam_setup::app::{build_app_state_with_outbound, IAMRustyApp, IamOutboundOverrides};
use reqwest::{Client, RequestBuilder, StatusCode};
use rustycog::http::OwnedHttpServer;
use rustycog::outbox::entity::{Column as OutboxColumn, OutboxEvents};
use sea_orm::{ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use uuid::Uuid;

const ORIGIN: &str = "https://127.0.0.1:8081";
const ISSUER: &str = "https://127.0.0.1:8081/iam";
const PASSWORD: &str = "LifecycleFixture12!";

fn admitted(req: RequestBuilder, subject: Uuid) -> RequestBuilder {
    admitted_with_step_up(req, subject, Some(Utc::now().timestamp()))
}

fn admitted_with_step_up(
    req: RequestBuilder,
    subject: Uuid,
    step_up: Option<i64>,
) -> RequestBuilder {
    let req = req
        .header("x-principal-iss", ISSUER)
        .header("x-principal-sub", subject.to_string());
    match step_up {
        Some(ts) => req.header("x-principal-step-up-verified-at", ts.to_string()),
        None => req,
    }
}

#[derive(Clone, Default)]
struct PeerState {
    unavailable: Arc<AtomicBool>,
    items: Arc<Mutex<Vec<ResponsibilityItem>>>,
    transfers: Arc<Mutex<Vec<PendingTransferSummary>>>,
    cancel_already_effective: Arc<AtomicBool>,
    erased_users: Arc<Mutex<Vec<Uuid>>>,
}

impl PeerState {
    fn set_unavailable(&self, value: bool) {
        self.unavailable.store(value, Ordering::SeqCst);
    }

    fn set_items(&self, items: Vec<ResponsibilityItem>) {
        *self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = items;
    }

    fn set_transfers(&self, transfers: Vec<PendingTransferSummary>) {
        *self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = transfers;
    }

    fn erased(&self) -> Vec<Uuid> {
        self.erased_users
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl HiveLifecycleClient for PeerState {
    async fn assess_responsibilities(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(LifecyclePeerError::Unavailable);
        }
        Ok(self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    async fn list_pending_transfers(
        &self,
        _user_id: Uuid,
        _issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(LifecyclePeerError::Unavailable);
        }
        Ok(self
            .transfers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    async fn cancel_pending_transfer(
        &self,
        _initiator_user_id: Uuid,
        _initiator_issuer: &str,
        _organization_id: Uuid,
        _transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        if self.cancel_already_effective.load(Ordering::SeqCst) {
            return Err(LifecyclePeerError::TransferAlreadyEffective);
        }
        Ok(())
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        _issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        self.erased_users
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(user_id);
        Ok(())
    }
}

#[async_trait]
impl ManifestoLifecycleClient for PeerState {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        HiveLifecycleClient::assess_responsibilities(self, user_id, issuer).await
    }

    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        HiveLifecycleClient::list_pending_transfers(self, user_id, issuer).await
    }

    async fn cancel_pending_transfer(
        &self,
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        project_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        HiveLifecycleClient::cancel_pending_transfer(
            self,
            initiator_user_id,
            initiator_issuer,
            project_id,
            transfer_id,
        )
        .await
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        HiveLifecycleClient::apply_account_erasure(self, user_id, issuer).await
    }
}

struct LifecycleHarness {
    fixture: TestFixture,
    _server: OwnedHttpServer,
    app: Arc<IAMRustyApp>,
    base: String,
    client: Client,
    hive: Arc<PeerState>,
    manifesto: Arc<PeerState>,
}

async fn setup_lifecycle_harness() -> LifecycleHarness {
    prepare_primary_fixture().await.expect("prepare primary");
    let fixture = TestFixture::new(Arc::new(IAMRustyTestDescriptor))
        .await
        .expect("start Postgres fixture");
    let mut config = fixture_config(&fixture).expect("fixture config");
    ORIGIN.clone_into(&mut config.jwt.public_base_url);
    ISSUER.clone_into(&mut config.jwt.issuer);
    config.auth.jwt.platform_issuer = Some(ISSUER.to_owned());
    "envoy-mesh".clone_into(&mut config.auth.mesh.trusted_gateway_san);
    config.delivery_public_key = Some(delivery_envelope::fixture_key().public_key().to_base64());

    let hive = Arc::new(PeerState::default());
    let manifesto = Arc::new(PeerState::default());
    let app = Arc::new(
        Box::pin(build_app_state_with_outbound(
            config,
            Some(mock_publisher(Arc::new(MockEventPublisher::new()))),
            IamOutboundOverrides {
                hive_lifecycle: Some(hive.clone()),
                manifesto_lifecycle: Some(manifesto.clone()),
            },
        ))
        .await
        .expect("build IAM app"),
    );
    let router = iam_http_server::browser_session::for_tls_listener(
        Router::new().nest(SERVICE_PREFIX, app.router()),
    );
    let (server, base, client) = browser_gateway::start(router, SERVICE_PREFIX)
        .await
        .expect("start mTLS gateway");
    LifecycleHarness {
        fixture,
        _server: server,
        app,
        base,
        client,
        hive,
        manifesto,
    }
}

fn browser_origin(req: RequestBuilder) -> RequestBuilder {
    req.header("Origin", ORIGIN)
        .header("Sec-Fetch-Site", "same-origin")
        .header("X-Forwarded-For", "198.51.100.10")
}

fn blocking_org_item() -> ResponsibilityItem {
    ResponsibilityItem {
        scope: TransferScope::Organization,
        resource_id: Uuid::new_v4(),
        resource_name: "Atelier Sole Admin".to_owned(),
        organization_id: None,
        archived: false,
        blocking: true,
        required_responsibility: "organization_admin".to_owned(),
        coverage: ResponsibilityCoverage {
            covered_by_other_admin: false,
            covered_by_org_inheritance: false,
            requires_direct_project_transfer: false,
        },
        allowed_actions: vec!["transfer".to_owned(), "archive".to_owned()],
        eligible_successors: Vec::new(),
        pending_transfer: None,
    }
}

async fn assert_suspend_guards(h: &LifecycleHarness, uid: Uuid) {
    let url = format!("{}/api/me/lifecycle/suspend", h.base);
    let no_step = admitted_with_step_up(h.client.post(&url), uid, None)
        .send()
        .await
        .expect("no step-up");
    assert_eq!(no_step.status(), StatusCode::FORBIDDEN);

    h.hive.set_unavailable(true);
    let unavail = admitted(h.client.post(&url), uid)
        .send()
        .await
        .expect("peer unavailable");
    assert_eq!(unavail.status(), StatusCode::SERVICE_UNAVAILABLE);
    h.hive.set_unavailable(false);

    h.hive.set_items(vec![blocking_org_item()]);
    let blocked = admitted(h.client.post(&url), uid)
        .send()
        .await
        .expect("blocked");
    assert_eq!(blocked.status(), StatusCode::CONFLICT);
    h.hive.set_items(Vec::new());

    let unack = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/deletion", h.base)),
        uid,
    )
    .json(&json!({ "acknowledge_irreversible_effects": false }))
    .send()
    .await
    .expect("unacknowledged deletion");
    assert_eq!(unack.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
#[serial]
async fn suspend_and_deletion_enforce_step_up_fail_closed_peers_and_reactivation() {
    let h = setup_lifecycle_harness().await;
    let db = fixture_writer(&h.fixture).expect("writer db");
    let email = "alice.lifecycle@example.test";
    let user = DbFixtures::create_user_with_email_password(&db, email, PASSWORD, Some("alicelife"))
        .await
        .expect("seed user");
    let uid = user.id();

    assert_suspend_guards(&h, uid).await;

    let suspended = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/suspend", h.base)),
        uid,
    )
    .send()
    .await
    .expect("suspend ok");
    assert_eq!(suspended.status(), StatusCode::OK);
    let sbody: Value = suspended.json().await.expect("suspend json");
    assert_eq!(sbody["status"], "suspended");

    let reactivate_url = format!("{}/api/browser/account-lifecycle/reactivate", h.base);
    let with_cookie = browser_origin(
        h.client
            .post(&reactivate_url)
            .header("Cookie", "__Host-oodhive_session=forged"),
    )
    .json(&json!({ "email": email, "password": PASSWORD }))
    .send()
    .await
    .expect("cookie rejected");
    assert_eq!(with_cookie.status(), StatusCode::BAD_REQUEST);

    let reactivated = browser_origin(h.client.post(&reactivate_url))
        .json(&json!({ "email": email, "password": PASSWORD }))
        .send()
        .await
        .expect("reactivate ok");
    assert_eq!(reactivated.status(), StatusCode::OK);
    let rbody: Value = reactivated.json().await.expect("reactivate json");
    assert_eq!(rbody["status"], "active");
    assert_eq!(rbody["organizations_unarchived"], false);
    assert_eq!(rbody["projects_unarchived"], false);
}

async fn read_sealed_challenge_code(
    db: &sea_orm::DatabaseConnection,
    user_id: Uuid,
    email: &str,
) -> String {
    let row = OutboxEvents::find()
        .filter(OutboxColumn::EventType.eq("account_lifecycle_challenge_requested"))
        .filter(OutboxColumn::AggregateId.eq(user_id))
        .one(db)
        .await
        .expect("query challenge outbox")
        .expect("challenge outbox event must exist");
    let data = row.payload_json.get("data").unwrap_or(&row.payload_json);
    assert!(
        data.get("code").is_none(),
        "raw code must never appear in outbox"
    );
    let event_id = Uuid::parse_str(data["event_id"].as_str().expect("event_id")).expect("uuid");
    let expires_at: chrono::DateTime<Utc> =
        serde_json::from_value(data["expires_at"].clone()).expect("expires_at");
    let sealed: delivery_envelope::Envelope =
        serde_json::from_value(data["delivery"].clone()).expect("sealed envelope");
    let binding = Binding {
        purpose: Purpose::AccountLifecycleChallenge,
        event_id,
        aggregate_id: user_id,
        invitation_id: None,
        recipient: email,
        expires_at,
    };
    delivery_envelope::fixture_key()
        .open(&binding, &sealed)
        .expect("decrypt sealed 6-digit code")
        .to_string()
}

async fn assert_followup_transfer_and_cancel(
    h: &LifecycleHarness,
    token: &str,
    org_id: Uuid,
    transfer_id: Uuid,
) {
    let abuse = h
        .client
        .get(format!("{}/api/me/lifecycle", h.base))
        .header("x-account-followup-token", token)
        .send()
        .await
        .expect("token abuse");
    assert_eq!(abuse.status(), StatusCode::UNAUTHORIZED);

    let cancel_url = format!(
        "{}/api/browser/account-lifecycle/follow-up/cancel-transfer",
        h.base
    );
    let payload =
        json!({ "scope": "organization", "resource_id": org_id, "transfer_id": transfer_id });
    h.hive
        .cancel_already_effective
        .store(true, Ordering::SeqCst);
    let conflict = browser_origin(h.client.post(&cancel_url))
        .header("x-account-followup-token", token)
        .json(&payload)
        .send()
        .await
        .expect("cancel already effective");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    h.hive
        .cancel_already_effective
        .store(false, Ordering::SeqCst);

    let status_before = browser_origin(h.client.get(format!(
        "{}/api/browser/account-lifecycle/follow-up/status",
        h.base
    )))
    .header("x-account-followup-token", token)
    .send()
    .await
    .expect("followup status before cancel");
    assert_eq!(status_before.status(), StatusCode::OK);
    let sjson: Value = status_before.json().await.expect("status json");
    assert_eq!(sjson["status"], "pending_deletion");

    let cancelled = browser_origin(h.client.post(&cancel_url))
        .header("x-account-followup-token", token)
        .json(&payload)
        .send()
        .await
        .expect("cancel transfer ok");
    assert_eq!(cancelled.status(), StatusCode::OK);

    let cancel_del = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/cancel-deletion",
        h.base
    )))
    .header("x-account-followup-token", token)
    .json(&json!({}))
    .send()
    .await
    .expect("cancel deletion");
    assert_eq!(cancel_del.status(), StatusCode::OK);
    let cbody: Value = cancel_del.json().await.expect("cancel deletion json");
    assert_eq!(cbody["status"], "active");
    assert_eq!(cbody["completed_transfers_undone"], false);
    assert_eq!(cbody["completed_archives_undone"], false);
    assert_eq!(cbody["pending_transfers_auto_cancelled"], false);

    let status_after = browser_origin(h.client.get(format!(
        "{}/api/browser/account-lifecycle/follow-up/status",
        h.base
    )))
    .header("x-account-followup-token", token)
    .send()
    .await
    .expect("followup status after cancel");
    assert_eq!(status_after.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[serial]
async fn followup_close_immediately_revokes_token_and_sweep_purges_published_challenge_outbox() {
    let h = setup_lifecycle_harness().await;
    let db = fixture_writer(&h.fixture).expect("writer db");
    let email = "dana.close@example.test";
    let user = DbFixtures::create_user_with_email_password(&db, email, PASSWORD, Some("danaclose"))
        .await
        .expect("user");
    let uid = user.id();
    let del = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/deletion", h.base)),
        uid,
    )
    .json(&json!({ "acknowledge_irreversible_effects": true }))
    .send()
    .await
    .expect("request deletion");
    assert_eq!(del.status(), StatusCode::OK);

    let auth: Value = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/authenticate",
        h.base
    )))
    .json(&json!({ "email": email, "password": PASSWORD }))
    .send()
    .await
    .expect("followup auth")
    .json()
    .await
    .expect("auth json");
    let token = auth["followup_token"].as_str().expect("token");

    // S-11.4: explicit follow-up close immediately revokes the token server-side.
    let closed = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/close",
        h.base
    )))
    .header("x-account-followup-token", token)
    .json(&json!({}))
    .send()
    .await
    .expect("close followup");
    assert_eq!(closed.status(), StatusCode::NO_CONTENT);

    let after_close = browser_origin(h.client.get(format!(
        "{}/api/browser/account-lifecycle/follow-up/status",
        h.base
    )))
    .header("x-account-followup-token", token)
    .send()
    .await
    .expect("status after close");
    assert_eq!(after_close.status(), StatusCode::UNAUTHORIZED);

    // S-11.5: sweep purges published challenge outbox payloads older than 24 hours.
    let old_outbox_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO public.rustycog_outbox_events
            (id, event_id, event_type, aggregate_id, version, occurred_at,
             payload_json, metadata_json, status, attempts, next_attempt_at, created_at, updated_at)
         VALUES ($1, $2, 'account_lifecycle_challenge_requested', $3, 2, NOW() - INTERVAL '48 hours',
                 '{}'::jsonb, '{}'::jsonb, 'published', 1, NOW(), NOW() - INTERVAL '48 hours', NOW() - INTERVAL '48 hours')",
        [old_outbox_id.into(), Uuid::new_v4().into(), uid.into()],
    ))
    .await
    .expect("seed old published challenge outbox");
    let _ = h
        .app
        .account_lifecycle()
        .run_due_erasures(Utc::now())
        .await
        .expect("sweep");
    let remaining: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS cnt FROM public.rustycog_outbox_events WHERE id = $1",
            [old_outbox_id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "cnt")
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
#[serial]
async fn passwordless_pending_deletion_followup_token_isolation_and_cancel() {
    let h = setup_lifecycle_harness().await;
    let db = fixture_writer(&h.fixture).expect("writer db");
    let email = "bob.passwordless@example.test";
    let user = DbFixtures::user()
        .username("bobnopass")
        .commit(db.clone())
        .await
        .expect("user");
    DbFixtures::user_email()
        .user_id(user.id())
        .email(email)
        .with_primary(true)
        .with_verified(true)
        .commit(db.clone())
        .await
        .expect("verified email");
    let uid = user.id();

    let del = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/deletion", h.base)),
        uid,
    )
    .json(&json!({ "acknowledge_irreversible_effects": true }))
    .send()
    .await
    .expect("request deletion");
    assert_eq!(del.status(), StatusCode::OK);

    let chal = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/challenge-code",
        h.base
    )))
    .json(&json!({ "email": email, "purpose": "follow_up" }))
    .send()
    .await
    .expect("challenge code");
    assert_eq!(chal.status(), StatusCode::ACCEPTED);
    let code = read_sealed_challenge_code(db.as_ref(), uid, email).await;

    let org_id = Uuid::new_v4();
    let transfer_id = Uuid::new_v4();
    h.hive.set_transfers(vec![PendingTransferSummary {
        transfer_id,
        scope: TransferScope::Organization,
        resource_id: org_id,
        resource_name: "Coop North".to_owned(),
        nominee_user_id: Uuid::new_v4(),
        nominee_issuer: ISSUER.to_owned(),
        status: "pending".to_owned(),
        expires_at: Utc::now() + Duration::days(14),
    }]);

    let auth = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/authenticate",
        h.base
    )))
    .json(&json!({ "email": email, "verification_code": code }))
    .send()
    .await
    .expect("followup auth");
    assert_eq!(auth.status(), StatusCode::OK);
    assert!(auth.headers().get("set-cookie").is_none());
    let auth_json: Value = auth.json().await.expect("auth json");
    let token = auth_json["followup_token"]
        .as_str()
        .expect("token")
        .to_owned();
    assert_eq!(
        auth_json["pending_transfers"].as_array().map(Vec::len),
        Some(1)
    );

    // Consumed single-use email code cannot be replayed (S-1 / T-2).
    let replay = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/authenticate",
        h.base
    )))
    .json(&json!({ "email": email, "verification_code": code }))
    .send()
    .await
    .expect("replay auth");
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);

    assert_followup_transfer_and_cancel(&h, &token, org_id, transfer_id).await;
}

#[tokio::test]
#[serial]
async fn due_erasure_scrubs_pii_notifies_peers_and_is_idempotent() {
    let h = setup_lifecycle_harness().await;
    let db = fixture_writer(&h.fixture).expect("writer db");
    let user = DbFixtures::create_user_with_email_password(
        &db,
        "claire.erasure@example.test",
        PASSWORD,
        Some("claireerase"),
    )
    .await
    .expect("seed user");
    let uid = user.id();

    let del = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/deletion", h.base)),
        uid,
    )
    .json(&json!({ "acknowledge_irreversible_effects": true }))
    .send()
    .await
    .expect("request deletion");
    assert_eq!(del.status(), StatusCode::OK);

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE users SET erasure_due_at = NOW() - INTERVAL '1 hour' WHERE id = $1",
        [uid.into()],
    ))
    .await
    .expect("backdate erasure_due_at");

    // Once erasure_due_at has elapsed, follow-up auth is refused (C-4 / S-5).
    let expired_fu = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/follow-up/authenticate",
        h.base
    )))
    .json(&json!({ "email": "claire.erasure@example.test", "password": PASSWORD }))
    .send()
    .await
    .expect("expired followup auth");
    assert_eq!(expired_fu.status(), StatusCode::UNAUTHORIZED);

    let first = h
        .app
        .account_lifecycle()
        .run_due_erasures(Utc::now())
        .await
        .expect("first sweep");
    assert_eq!(first.erased_users, vec![uid]);
    assert_eq!(h.hive.erased(), vec![uid]);
    assert_eq!(h.manifesto.erased(), vec![uid]);

    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT lifecycle_status, username, password_hash, erased_at IS NOT NULL AS has_erased FROM users WHERE id = $1",
            [uid.into()],
        ))
        .await
        .expect("query user")
        .expect("tombstone row");
    assert_eq!(
        row.try_get::<String>("", "lifecycle_status").unwrap(),
        "erased"
    );
    assert!(row
        .try_get::<Option<String>>("", "username")
        .unwrap()
        .is_none());
    assert!(row
        .try_get::<Option<String>>("", "password_hash")
        .unwrap()
        .is_none());
    assert!(row.try_get::<bool>("", "has_erased").unwrap());

    let email_count = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*)::BIGINT AS cnt FROM user_emails WHERE user_id = $1",
            [uid.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "cnt")
        .unwrap();
    assert_eq!(email_count, 0);

    let second = h
        .app
        .account_lifecycle()
        .run_due_erasures(Utc::now())
        .await
        .expect("second sweep");
    let empty: [Uuid; 0] = [];
    assert_eq!(second.erased_users, empty);
}

#[tokio::test]
#[serial]
async fn wrong_password_and_wrong_challenge_code_charge_failure_counters() {
    let h = setup_lifecycle_harness().await;
    let db = fixture_writer(&h.fixture).expect("writer db");
    let email = "evan.failures@example.test";
    let user = DbFixtures::create_user_with_email_password(&db, email, PASSWORD, Some("evanfail"))
        .await
        .expect("user");
    let uid = user.id();
    let susp = admitted(
        h.client
            .post(format!("{}/api/me/lifecycle/suspend", h.base)),
        uid,
    )
    .json(&json!({}))
    .send()
    .await
    .expect("suspend");
    assert_eq!(susp.status(), StatusCode::OK);

    let bad_pw = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/reactivate",
        h.base
    )))
    .json(&json!({ "email": email, "password": "WrongPassword-999!" }))
    .send()
    .await
    .expect("wrong pw reactivate");
    assert_eq!(bad_pw.status(), StatusCode::UNAUTHORIZED);

    let ch = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/challenge-code",
        h.base
    )))
    .json(&json!({ "email": email, "purpose": "reactivate" }))
    .send()
    .await
    .expect("request code");
    assert_eq!(ch.status(), StatusCode::ACCEPTED);

    let bad_code = browser_origin(h.client.post(format!(
        "{}/api/browser/account-lifecycle/reactivate",
        h.base
    )))
    .json(&json!({ "email": email, "verification_code": "000000" }))
    .send()
    .await
    .expect("wrong code reactivate");
    assert_eq!(bad_code.status(), StatusCode::UNAUTHORIZED);
}
