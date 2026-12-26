mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{HiveTestDescriptor, HiveTestFixture};
use hive_application::HiveOutboxUnitOfWork;
use hive_domain::Organization;
use hive_events::{HiveDomainEvent, OrganizationCreatedEvent};
use hive_infra::repository::entity::prelude::Organizations;
use hive_infra::HiveOutboxUnitOfWorkImpl;
use rustycog::core::error::{DomainError, ServiceError};
use rustycog::events::{DomainEvent, EventPublisher};
use rustycog::outbox::{
    entity::{
        Column as OutboxColumn, OutboxEvents, STATUS_FAILED, STATUS_PENDING, STATUS_PUBLISHED,
    },
    OutboxConfig, OutboxDispatcher, OutboxRecorder,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use uuid::Uuid;

const TEST_ISSUER: &str = "http://127.0.0.1/iam";

struct TestPublisher {
    should_fail: bool,
    published_event_ids: Mutex<Vec<Uuid>>,
}

impl TestPublisher {
    const fn success() -> Self {
        Self {
            should_fail: false,
            published_event_ids: Mutex::new(Vec::new()),
        }
    }

    const fn failure() -> Self {
        Self {
            should_fail: true,
            published_event_ids: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl EventPublisher<DomainError> for TestPublisher {
    async fn publish(&self, event: &dyn DomainEvent) -> Result<(), DomainError> {
        if self.should_fail {
            return Err(DomainError::external_service_error(
                "test-publisher",
                "forced publish failure",
            ));
        }

        self.published_event_ids
            .lock()
            .expect("published event lock poisoned")
            .push(event.event_id());
        Ok(())
    }

    async fn publish_batch(&self, events: &[Box<dyn DomainEvent>]) -> Result<(), DomainError> {
        for event in events {
            self.publish(event.as_ref()).await?;
        }
        Ok(())
    }

    async fn health_check(&self) -> Result<(), DomainError> {
        Ok(())
    }
}

#[derive(Debug)]
struct BadEvent {
    event_id: Uuid,
}

impl DomainEvent for BadEvent {
    fn event_type(&self) -> &'static str {
        "bad_hive_test_event"
    }

    fn event_id(&self) -> Uuid {
        self.event_id
    }

    fn aggregate_id(&self) -> Uuid {
        self.event_id
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }

    fn version(&self) -> u32 {
        1
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        Err(ServiceError::internal("forced serialization failure"))
    }

    fn metadata(&self) -> HashMap<String, String> {
        HashMap::new()
    }
}

#[tokio::test]
async fn invitation_delivery_cannot_be_acknowledged_on_a_disabled_route() {
    use hive_events::{InvitationCreatedEvent, InvitationCreatedEventData};
    use hive_infra::HiveOutboxPublisher;

    let delivery = InvitationCreatedEvent::new(
        InvitationCreatedEventData {
            organization_id: Uuid::new_v4(),
            organization_name: "Synthetic workspace".into(),
            invitation_id: Uuid::new_v4(),
            email: "fixture@example.test".into(),
            roles: vec![],
            invited_by_user_id: Uuid::new_v4(),
            expires_at: chrono::Utc::now() + chrono::Duration::days(7),
        },
        &"b".repeat(64),
        &delivery_envelope::fixture_key().public_key(),
    )
    .unwrap();
    let mut event = HiveDomainEvent::InvitationCreated(delivery);
    let transport = Arc::new(TestPublisher::success());
    let disabled = HiveOutboxPublisher::new(transport.clone(), false);
    assert!(disabled.publish(&event).await.is_err());
    assert!(transport.published_event_ids.lock().unwrap().is_empty());
    let live = HiveOutboxPublisher::new(transport.clone(), true);
    live.publish(&event).await.unwrap();
    if let HiveDomainEvent::InvitationCreated(ref mut intent) = event {
        intent.base.version = 1;
    }
    assert!(live.publish(&event).await.is_err());
    assert_eq!(
        *transport.published_event_ids.lock().unwrap(),
        vec![event.event_id()]
    );
}

fn organization_created_event() -> HiveDomainEvent {
    let organization_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    HiveDomainEvent::OrganizationCreated(OrganizationCreatedEvent::new(
        organization_id,
        "Hive Outbox Test".to_string(),
        format!("hive-outbox-{}", &organization_id.to_string()[..8]),
        owner_id,
        chrono::Utc::now(),
    ))
}

#[tokio::test]
#[serial]
async fn hive_outbox_uow_records_pending_event() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let event = organization_created_event();
    let event_id = event.event_id();
    let aggregate_id = event.aggregate_id();

    HiveOutboxUnitOfWorkImpl::new(db_pool, OutboxRecorder::new())
        .record_event(event.into())
        .await
        .expect("outbox recording should succeed");

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");

    assert_eq!(outbox_row.status, STATUS_PENDING);
    assert_eq!(outbox_row.aggregate_id, aggregate_id);
    assert_eq!(outbox_row.event_type, "organization_created");
}

#[tokio::test]
#[serial]
async fn hive_outbox_uow_rolls_back_failed_recording() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let event_id = Uuid::new_v4();
    let error = HiveOutboxUnitOfWorkImpl::new(db_pool, OutboxRecorder::new())
        .record_event(Box::new(BadEvent { event_id }))
        .await
        .expect_err("bad event should fail outbox recording");
    assert!(
        error.to_string().contains("forced serialization failure"),
        "unexpected error: {error}"
    );

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed");
    assert!(outbox_row.is_none(), "failed recording should roll back");
}

#[tokio::test]
#[serial]
async fn hive_outbox_dispatcher_marks_success_published() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let event = organization_created_event();
    let event_id = event.event_id();
    HiveOutboxUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new())
        .record_event(event.into())
        .await
        .expect("outbox recording should succeed");

    OutboxDispatcher::new(
        db_pool,
        Arc::new(TestPublisher::success()),
        OutboxConfig::default(),
    )
    .dispatch_once()
    .await
    .expect("dispatch should succeed");

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_PUBLISHED);
}

#[tokio::test]
#[serial]
async fn hive_outbox_dispatcher_marks_failure_retryable() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let event = organization_created_event();
    let event_id = event.event_id();
    HiveOutboxUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new())
        .record_event(event.into())
        .await
        .expect("outbox recording should succeed");

    OutboxDispatcher::new(
        db_pool,
        Arc::new(TestPublisher::failure()),
        OutboxConfig::default(),
    )
    .dispatch_once()
    .await
    .expect("dispatch failure should be recorded, not returned");

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_FAILED);
    assert_eq!(outbox_row.attempts, 1);
    assert!(outbox_row.last_error.is_some());
}

#[tokio::test]
#[serial]
async fn hive_create_organization_rolls_back_when_outbox_fails() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let organization = Organization::new(
        "Atomic Rollback Org".to_string(),
        format!("atomic-rollback-{}", &Uuid::new_v4().to_string()[..8]),
        None,
        Uuid::new_v4(),
    )
    .expect("valid organization");
    let organization_id = organization.id;
    let event_id = Uuid::new_v4();

    let error = HiveOutboxUnitOfWorkImpl::new(db_pool, OutboxRecorder::new())
        .create_organization(
            organization,
            TEST_ISSUER.to_string(),
            hive_domain::port::custody::Selection {
                mode: hive_domain::port::custody::Mode::Dedicated,
                intent: Uuid::new_v4(),
            },
            Box::new(BadEvent { event_id }),
        )
        .await
        .expect_err("bad event should fail the whole transaction");
    assert!(
        error.to_string().contains("forced serialization failure"),
        "unexpected error: {error}"
    );

    let persisted_org = Organizations::find_by_id(organization_id)
        .one(db.as_ref())
        .await
        .expect("organization lookup should succeed");
    assert!(
        persisted_org.is_none(),
        "organization row should roll back with the outbox"
    );

    let persisted_outbox = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed");
    assert!(
        persisted_outbox.is_none(),
        "outbox row should roll back with the organization"
    );
}

#[tokio::test]
#[serial]
async fn hive_create_organization_records_domain_and_outbox_together() {
    let descriptor = Arc::new(HiveTestDescriptor);
    let fixture = HiveTestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.fixture.database.as_ref().unwrap().pool.clone();

    let organization = Organization::new(
        "Atomic Success Org".to_string(),
        format!("atomic-success-{}", &Uuid::new_v4().to_string()[..8]),
        None,
        Uuid::new_v4(),
    )
    .expect("valid organization");
    let organization_id = organization.id;
    let event = HiveDomainEvent::OrganizationCreated(OrganizationCreatedEvent::new(
        organization.id,
        organization.name.clone(),
        organization.slug.clone(),
        organization.owner_user_id,
        organization.created_at,
    ));
    let event_id = event.event_id();

    HiveOutboxUnitOfWorkImpl::new(db_pool, OutboxRecorder::new())
        .create_organization(
            organization,
            TEST_ISSUER.to_string(),
            hive_domain::port::custody::Selection {
                mode: hive_domain::port::custody::Mode::Shared,
                intent: Uuid::new_v4(),
            },
            event.into(),
        )
        .await
        .expect("organization and outbox should commit together");

    let persisted_org = Organizations::find_by_id(organization_id)
        .one(db.as_ref())
        .await
        .expect("organization lookup should succeed")
        .expect("organization row should exist");
    assert_eq!(persisted_org.id, organization_id);

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_PENDING);
    assert_eq!(outbox_row.aggregate_id, organization_id);
    assert_eq!(outbox_row.event_type, "organization_created");
}

async fn connect_hive_nobypassrls_pool(
    admin_db: &sea_orm::DatabaseConnection,
    base_url: &str,
) -> (
    rustycog::db::DbConnectionPool,
    Arc<sea_orm::DatabaseConnection>,
) {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use sea_orm_migration::{MigratorTrait, SchemaManager};

    let cred = format!("rls_{}", Uuid::new_v4().simple());
    admin_db
        .execute_unprepared(&format!(
            "DO $$ BEGIN \
             IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hive_app') THEN \
               CREATE ROLE hive_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS; \
             END IF; \
             ALTER ROLE hive_app WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS PASSWORD '{cred}'; \
             END $$;"
        ))
        .await
        .expect("provision hive_app NOBYPASSRLS role");
    let rls = hive_migration::Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261226_000001_tenant_rls_policies")
        .expect("hive RLS migration");
    rls.up(&SchemaManager::new(admin_db))
        .await
        .expect("apply hive_app RLS grants");
    let mut parsed = reqwest::Url::parse(base_url).expect("parse db url");
    parsed.set_username("hive_app").expect("set user");
    parsed.set_password(Some(&cred)).expect("set cred");
    let pool = rustycog::db::DbConnectionPool::new_from_url(parsed.as_str(), vec![])
        .await
        .expect("connect as hive_app");
    let conn = pool.get_write_connection();
    let role_check = conn
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_user = 'hive_app' AND NOT rolsuper AND NOT rolbypassrls AS ok \
             FROM pg_roles WHERE rolname = current_user",
        ))
        .await
        .expect("role check")
        .expect("role row");
    assert!(role_check.try_get::<bool>("", "ok").expect("bool"));
    (pool, conn)
}

async fn assert_hive_rls_isolation(app_db: &sea_orm::DatabaseConnection, org_a: Uuid, org_b: Uuid) {
    use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

    let unscoped = app_db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT count(*) AS cnt FROM organizations",
        ))
        .await
        .expect("unscoped query")
        .expect("count row");
    assert_eq!(unscoped.try_get::<i64>("", "cnt").expect("cnt"), 0);

    let txn = app_db.begin().await.expect("begin");
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT set_config('app.current_org_id', $1, true)",
        [org_a.to_string().into()],
    ))
    .await
    .expect("scope to org_a");
    let visible = txn
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT count(*) AS cnt FROM organizations",
        ))
        .await
        .expect("scoped count")
        .expect("row");
    assert_eq!(visible.try_get::<i64>("", "cnt").expect("cnt"), 1);
    let cross_update = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE organizations SET name = 'hijacked' WHERE id = $1",
            [org_b.into()],
        ))
        .await
        .expect("cross update");
    assert_eq!(cross_update.rows_affected(), 0);
    txn.rollback().await.expect("rollback");
}

#[tokio::test]
#[serial]
async fn hive_app_nobypassrls_enforces_rls_and_supports_full_org_lifecycle() {
    use hive_domain::port::repository::OrganizationReadRepository;
    use hive_infra::repository::OrganizationReadRepositoryImpl;

    let fixture = HiveTestFixture::new(Arc::new(HiveTestDescriptor))
        .await
        .expect("hive fixture");
    let database = fixture.fixture.database.as_ref().expect("database");
    let (app_pool, app_db) =
        connect_hive_nobypassrls_pool(fixture.db().as_ref(), &database.database_url).await;
    let uow = HiveOutboxUnitOfWorkImpl::new(app_pool, OutboxRecorder::new());
    let read_repo = OrganizationReadRepositoryImpl::new(app_db.clone());

    let org_a = Organization::new(
        "Tenant A".into(),
        format!("rls-a-{}", &Uuid::new_v4().to_string()[..8]),
        None,
        Uuid::new_v4(),
    )
    .expect("org a");
    let org_b = Organization::new(
        "Tenant B".into(),
        format!("rls-b-{}", &Uuid::new_v4().to_string()[..8]),
        None,
        Uuid::new_v4(),
    )
    .expect("org b");
    for org in [&org_a, &org_b] {
        let ev = HiveDomainEvent::OrganizationCreated(OrganizationCreatedEvent::new(
            org.id,
            org.name.clone(),
            org.slug.clone(),
            org.owner_user_id,
            org.created_at,
        ));
        uow.create_organization(
            org.clone(),
            TEST_ISSUER.into(),
            hive_domain::port::custody::Selection {
                mode: hive_domain::port::custody::Mode::Shared,
                intent: Uuid::new_v4(),
            },
            ev.into(),
        )
        .await
        .expect("create org under hive_app NOBYPASSRLS");
    }

    let mut updated_a = read_repo
        .find_by_id(&org_a.id)
        .await
        .expect("scoped read org a")
        .expect("org a visible");
    updated_a.name = "Tenant A Updated".into();
    let update_ev = HiveDomainEvent::OrganizationCreated(OrganizationCreatedEvent::new(
        updated_a.id,
        updated_a.name.clone(),
        updated_a.slug.clone(),
        updated_a.owner_user_id,
        updated_a.created_at,
    ));
    let saved_a = uow
        .update_organization(updated_a, update_ev.into())
        .await
        .expect("update org a under hive_app NOBYPASSRLS");
    assert_eq!(saved_a.name, "Tenant A Updated");
    assert_hive_rls_isolation(app_db.as_ref(), org_a.id, org_b.id).await;
}
