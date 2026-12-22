mod common;
#[path = "transaction_readiness_tests/publication.rs"]
mod publication;
#[path = "transaction_readiness_tests/runtime_limits.rs"]
mod runtime_limits;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use common::{ManifestoTestDescriptor, TestFixture};
use manifesto_application::ProjectAuthorizationUnitOfWork;
use manifesto_domain::{
    value_objects::{MemberSource, OwnerType, Visibility},
    Project, ProjectMember,
};
use manifesto_events::{
    ManifestoDomainEvent, MemberAddedEvent, ProjectCreatedEvent, ProjectUpdatedEvent,
    ProjectVisibilityChangedEvent,
};
use manifesto_infra::{
    repository::entity::{prelude::*, project_members, role_permissions},
    ProjectAuthorizationUnitOfWorkImpl,
};
use rustycog::core::error::DomainError;
use rustycog::events::{DomainEvent, EventPublisher};
use rustycog::outbox::{
    entity::{
        Column as OutboxColumn, OutboxEvents, STATUS_FAILED, STATUS_PENDING, STATUS_PUBLISHED,
    },
    OutboxConfig, OutboxDispatcher, OutboxRecorder,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, PaginatorTrait, QueryFilter,
    Statement,
};
use serial_test::serial;
use uuid::Uuid;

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

#[tokio::test]
#[serial]
async fn project_creation_unit_of_work_rolls_back_on_permission_failure() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Transactional Rollback Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));

    let event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());
    let error = uow
        .create_project_with_owner_permissions(
            project,
            owner_member,
            &["project", "missing-transaction-test-resource"],
            event.into(),
        )
        .await
        .expect_err("missing resource should fail transaction");

    assert!(
        error.to_string().contains("Resource"),
        "unexpected error: {error}"
    );

    let persisted_project = Projects::find_by_id(project_id)
        .one(db.as_ref())
        .await
        .expect("project lookup should succeed");
    assert!(persisted_project.is_none(), "project row should roll back");

    let persisted_members = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .all(db.as_ref())
        .await
        .expect("member lookup should succeed");
    assert!(
        persisted_members.is_empty(),
        "owner member row should roll back"
    );

    let persisted_role_permissions = RolePermissions::find()
        .filter(role_permissions::Column::ProjectId.eq(project_id))
        .all(db.as_ref())
        .await
        .expect("role permission lookup should succeed");
    assert!(
        persisted_role_permissions.is_empty(),
        "role permission rows should roll back"
    );

    let persisted_outbox_rows = OutboxEvents::find()
        .filter(OutboxColumn::AggregateId.eq(project_id))
        .all(db.as_ref())
        .await
        .expect("outbox lookup should succeed");
    assert!(
        persisted_outbox_rows.is_empty(),
        "outbox row should roll back with domain rows"
    );
}

#[tokio::test]
#[serial]
async fn project_creation_unit_of_work_records_project_created_in_outbox() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Outbox Recorded Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let event_id = event.event_id();
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));

    let uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());
    uow.create_project_with_owner_permissions(
        project,
        owner_member,
        &["project", "component", "member"],
        event.into(),
    )
    .await
    .expect("project creation should succeed");

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");

    assert_eq!(outbox_row.status, STATUS_PENDING);
    assert_eq!(outbox_row.aggregate_id, project_id);
    assert_eq!(outbox_row.event_type, "project_created");
    let position: serde_json::Value = serde_json::from_str(
        outbox_row.metadata_json["authorization_position_v1"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let entry = journal_entry(db.as_ref(), project_id, 1).await;
    assert_eq!(entry["position"], position);
    assert_eq!(entry["events"], serde_json::json!([event_id]));
    assert_eq!(entry["delta"]["removed"], serde_json::json!([]));
    assert_eq!(entry["delta"]["added"].as_array().unwrap().len(), 2);
}

async fn journal_entry(
    db: &sea_orm::DatabaseConnection,
    project: Uuid,
    generation: i64,
) -> serde_json::Value {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT payload FROM authorization_journal WHERE root_id=$1 AND generation=$2",
        [project.into(), generation.into()],
    ))
    .await
    .unwrap()
    .expect("one durable generation")
    .try_get("", "payload")
    .unwrap()
}

#[tokio::test]
#[serial]
async fn visibility_changed_is_recorded_in_the_same_transaction_as_the_project() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Visibility Outbox Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let event = ManifestoDomainEvent::ProjectVisibilityChanged(ProjectVisibilityChangedEvent::new(
        project_id,
        project.owner_type.as_str().to_string(),
        project.owner_id,
        "private".to_string(),
        "internal".to_string(),
        owner_id,
        project.updated_at,
    ));
    let event_id = event.event_id();
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());
    uow.save_project_with_events(project, vec![event.into()])
        .await
        .expect("visibility outbox write should succeed");

    let persisted_project = Projects::find_by_id(project_id)
        .one(db.as_ref())
        .await
        .expect("project lookup should succeed")
        .expect("project row should exist");
    assert_eq!(persisted_project.id, project_id);

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_PENDING);
    assert_eq!(outbox_row.event_type, "project_visibility_changed");
    // The supplied event claims an internal audience. The stored personal,
    // private project has no organization userset and no wildcard.
    let entry = journal_entry(db.as_ref(), project_id, 1).await;
    assert_eq!(entry["delta"]["added"], serde_json::json!([]));
    assert_eq!(entry["delta"]["removed"], serde_json::json!([]));
}

#[tokio::test]
#[serial]
async fn member_added_is_recorded_in_the_same_transaction_as_the_member() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let joiner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Member Outbox Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Public)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));
    let created_event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());
    uow.create_project_with_owner_permissions(
        project,
        owner_member,
        &["project", "component", "member"],
        created_event.into(),
    )
    .await
    .expect("project creation should succeed");

    let joiner = ProjectMember::new(project_id, joiner_id, MemberSource::Direct, Some(joiner_id));
    let member_event = ManifestoDomainEvent::MemberAdded(MemberAddedEvent::new(
        project_id,
        joiner.id,
        joiner.user_id,
        "read".to_string(),
        "project".to_string(),
        joiner_id,
        joiner.added_at,
    ));
    let event_id = member_event.event_id();
    uow.save_member_with_permission_and_event(joiner, "project", "write", 100, member_event.into())
        .await
        .expect("member outbox write should succeed");

    let persisted_members = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::UserId.eq(joiner_id))
        .all(db.as_ref())
        .await
        .expect("member lookup should succeed");
    assert_eq!(persisted_members.len(), 1);

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_PENDING);
    assert_eq!(outbox_row.event_type, "member_added");
}

#[tokio::test]
#[serial]
async fn concurrent_member_joins_cannot_exceed_the_project_limit() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Concurrent Member Limit Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Public)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));
    let created_event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new())
        .create_project_with_owner_permissions(
            project,
            owner_member,
            &["project", "component", "member"],
            created_event.into(),
        )
        .await
        .expect("project creation should succeed");

    let first_user = Uuid::new_v4();
    let second_user = Uuid::new_v4();
    let first_member = ProjectMember::new(
        project_id,
        first_user,
        MemberSource::Direct,
        Some(first_user),
    );
    let second_member = ProjectMember::new(
        project_id,
        second_user,
        MemberSource::Direct,
        Some(second_user),
    );
    let first_event = ManifestoDomainEvent::MemberAdded(MemberAddedEvent::new(
        project_id,
        first_member.id,
        first_user,
        "read".to_string(),
        "project".to_string(),
        first_user,
        first_member.added_at,
    ));
    let second_event = ManifestoDomainEvent::MemberAdded(MemberAddedEvent::new(
        project_id,
        second_member.id,
        second_user,
        "read".to_string(),
        "project".to_string(),
        second_user,
        second_member.added_at,
    ));
    let first_uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new());
    let second_uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());

    let (first_result, second_result) = tokio::join!(
        first_uow.save_member_with_permission_and_event(
            first_member,
            "project",
            "read",
            2,
            first_event.into(),
        ),
        second_uow.save_member_with_permission_and_event(
            second_member,
            "project",
            "read",
            2,
            second_event.into(),
        )
    );

    assert_eq!(
        usize::from(first_result.is_ok()) + usize::from(second_result.is_ok()),
        1
    );
    let active_members = ProjectMembers::find()
        .filter(project_members::Column::ProjectId.eq(project_id))
        .filter(project_members::Column::RemovedAt.is_null())
        .count(db.as_ref())
        .await
        .expect("member count should succeed");
    assert_eq!(
        active_members, 2,
        "owner plus exactly one concurrent joiner"
    );
}

#[tokio::test]
#[serial]
async fn outbox_dispatcher_publish_failure_keeps_project_and_schedules_retry() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Outbox Retry Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let event_id = event.event_id();
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));

    ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new())
        .create_project_with_owner_permissions(
            project,
            owner_member,
            &["project", "component", "member"],
            event.into(),
        )
        .await
        .expect("project creation should succeed");

    let dispatcher = OutboxDispatcher::new(
        db_pool,
        Arc::new(TestPublisher::failure()),
        OutboxConfig::default(),
    );

    dispatcher
        .dispatch_once()
        .await
        .expect("dispatch cycle should complete");

    let persisted_project = Projects::find_by_id(project_id)
        .one(db.as_ref())
        .await
        .expect("project lookup should succeed");
    assert!(persisted_project.is_some(), "project should stay committed");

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
async fn disposable_fixture_reset_does_not_silently_retain_previous_test_tables() {
    let first = TestFixture::new(Arc::new(ManifestoTestDescriptor))
        .await
        .unwrap();
    first
        .db()
        .execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "CREATE TABLE fixture_isolation_probe (id integer PRIMARY KEY)",
        ))
        .await
        .unwrap();
    drop(first);
    let second = TestFixture::new(Arc::new(ManifestoTestDescriptor))
        .await
        .unwrap();
    let row = second
        .db()
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT to_regclass('public.fixture_isolation_probe') IS NULL AS absent",
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(
        row.try_get::<bool>("", "absent").unwrap(),
        "the mandatory disposable reset must not retain preceding fixture data"
    );
    assert_eq!(
        OutboxEvents::find()
            .all(second.db().as_ref())
            .await
            .unwrap()
            .len(),
        0,
        "the next fixture starts with an empty outbox"
    );
}

#[tokio::test]
#[serial]
async fn outbox_dispatcher_publish_success_marks_outbox_row_published() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Outbox Published Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let event_id = event.event_id();
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));

    ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new())
        .create_project_with_owner_permissions(
            project,
            owner_member,
            &["project", "component", "member"],
            event.into(),
        )
        .await
        .expect("project creation should succeed");

    let publisher = Arc::new(TestPublisher::success());
    let dispatcher = OutboxDispatcher::new(db_pool, publisher.clone(), OutboxConfig::default());

    dispatcher
        .dispatch_once()
        .await
        .expect("dispatch cycle should complete");

    let outbox_row = OutboxEvents::find()
        .filter(OutboxColumn::EventId.eq(event_id))
        .one(db.as_ref())
        .await
        .expect("outbox lookup should succeed")
        .expect("outbox row should exist");
    assert_eq!(outbox_row.status, STATUS_PUBLISHED);

    let published_event_ids = publisher
        .published_event_ids
        .lock()
        .expect("published event lock poisoned");
    assert_eq!(published_event_ids.as_slice(), &[event_id]);
}

#[tokio::test]
#[serial]
async fn concurrent_project_updates_only_one_commits() {
    let descriptor = Arc::new(ManifestoTestDescriptor);
    let fixture = TestFixture::new(descriptor)
        .await
        .expect("failed to create test fixture");
    let db = fixture.db();
    let db_pool = fixture.database.as_ref().unwrap().pool.clone();

    let owner_id = Uuid::new_v4();
    let project = Project::builder()
        .name("Concurrent Put Project".to_string())
        .owner_type(OwnerType::Personal)
        .owner_id(owner_id)
        .created_by(owner_id)
        .visibility(Visibility::Private)
        .build()
        .expect("valid project");
    let project_id = project.id;
    let owner_member =
        ProjectMember::new(project_id, owner_id, MemberSource::Direct, Some(owner_id));
    let created_event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_string(),
        project.owner_id,
        owner_id,
        project.visibility.as_str().to_string(),
        project.created_at,
    ));
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new());
    let (created, _) = uow
        .create_project_with_owner_permissions(
            project,
            owner_member,
            &["project", "component", "member"],
            created_event.into(),
        )
        .await
        .expect("create");

    let mut first = created.clone();
    first.revision = first.revision.saturating_add(1);
    first.name = "first-win".to_string();
    let mut second = created;
    second.revision = second.revision.saturating_add(1);
    second.name = "second-win".to_string();

    let first_event = ManifestoDomainEvent::ProjectUpdated(ProjectUpdatedEvent::new(
        project_id,
        first.name.clone(),
        vec!["name".to_string()],
        owner_id,
        Utc::now(),
    ));
    let second_event = ManifestoDomainEvent::ProjectUpdated(ProjectUpdatedEvent::new(
        project_id,
        second.name.clone(),
        vec!["name".to_string()],
        owner_id,
        Utc::now(),
    ));
    let first_uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool.clone(), OutboxRecorder::new());
    let second_uow = ProjectAuthorizationUnitOfWorkImpl::new(db_pool, OutboxRecorder::new());
    let (first_result, second_result) = tokio::join!(
        first_uow.save_project_with_events(first, vec![first_event.into()]),
        second_uow.save_project_with_events(second, vec![second_event.into()]),
    );

    assert_eq!(
        usize::from(first_result.is_ok()) + usize::from(second_result.is_ok()),
        1
    );
    let persisted = Projects::find_by_id(project_id)
        .one(db.as_ref())
        .await
        .expect("lookup")
        .expect("project");
    assert_eq!(persisted.revision, 1);
    assert!(persisted.name == "first-win" || persisted.name == "second-win");
}

struct StubOrgProof(Option<authorization_journal::Level>);

#[async_trait]
impl authorization_journal::OrganizationProof for StubOrgProof {
    async fn prove(
        &self,
        question: authorization_journal::Question,
    ) -> Result<authorization_journal::OrganizationEvidence, authorization_journal::Error> {
        Ok(authorization_journal::OrganizationEvidence {
            question,
            stream: Uuid::new_v4(),
            resource: authorization_journal::Head {
                committed: 1,
                projected: 1,
            },
            principal: Some(authorization_journal::Head {
                committed: 1,
                projected: 1,
            }),
            level: self.0,
        })
    }
}

async fn seed_public_personal_project(
    uow: &ProjectAuthorizationUnitOfWorkImpl,
    owner: Uuid,
) -> Project {
    let project = Project::builder()
        .name("Revocation Authority Project".into())
        .owner_type(OwnerType::Personal)
        .owner_id(owner)
        .created_by(owner)
        .status(manifesto_domain::value_objects::ProjectStatus::Active)
        .visibility(Visibility::Public)
        .build()
        .unwrap();
    let owner_member = ProjectMember::new(project.id, owner, MemberSource::Direct, Some(owner));
    let created = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        "personal".into(),
        owner,
        owner,
        "public".into(),
        project.created_at,
    ));
    uow.create_project_with_owner_permissions(
        project,
        owner_member,
        &["project", "component", "member"],
        created.into(),
    )
    .await
    .unwrap()
    .0
}

#[tokio::test]
#[serial]
async fn manifesto_authorization_authority_revalidates_public_and_org_projects() {
    use manifesto_infra::authorization::{
        HierarchyAwareChecker, ManifestoAuthorizationAuthority, ProjectHierarchyCache,
    };
    use rustycog::permission::{
        CachedPermissionChecker, InMemoryPermissionChecker, Permission, PermissionChecker,
        PrincipalPolicy, PrincipalRef, ResourceRef, Subject,
    };
    use std::time::Duration;

    let fixture = TestFixture::new(Arc::new(ManifestoTestDescriptor))
        .await
        .unwrap();
    let db = fixture.db();
    let pool = fixture.database.as_ref().unwrap().pool.clone();
    let policy = PrincipalPolicy::new("https://platform.example/iam", false).unwrap();
    let (owner, org) = (Uuid::new_v4(), Uuid::new_v4());
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(pool, OutboxRecorder::new());
    let mut saved = seed_public_personal_project(&uow, owner).await;
    let project_id = saved.id;

    let hierarchy = Arc::new(ProjectHierarchyCache::new());
    let authority = Arc::new(ManifestoAuthorizationAuthority::new(
        db.clone(),
        policy.clone(),
        hierarchy.clone(),
        Some(Arc::new(StubOrgProof(Some(
            authorization_journal::Level::Admin,
        )))),
    ));
    let (scoped, _inv) = CachedPermissionChecker::with_invalidation(
        Arc::new(InMemoryPermissionChecker::new()),
        Duration::from_secs(15),
        100,
        authority,
    );
    let checker = HierarchyAwareChecker {
        db,
        hierarchy,
        inner: Arc::new(scoped),
    };
    let res = ResourceRef::new("project", project_id);
    assert!(checker
        .check(Subject::wildcard(), Permission::Read, res)
        .await
        .unwrap());
    let owner_sub = Subject::from_principal(
        PrincipalRef::new(&policy.platform_issuer, owner).unwrap(),
        &policy,
    )
    .unwrap();
    assert!(checker
        .check(owner_sub, Permission::Owner, res)
        .await
        .unwrap());
    let admin = Subject::from_principal(
        PrincipalRef::new(&policy.platform_issuer, Uuid::new_v4()).unwrap(),
        &policy,
    )
    .unwrap();
    assert!(checker
        .check(
            admin,
            Permission::Admin,
            ResourceRef::new("organization", org)
        )
        .await
        .unwrap());

    saved.visibility = Visibility::Private;
    saved.revision += 1;
    let vis_evt =
        ManifestoDomainEvent::ProjectVisibilityChanged(ProjectVisibilityChangedEvent::new(
            project_id,
            "personal".into(),
            owner,
            "public".into(),
            "private".into(),
            owner,
            Utc::now(),
        ));
    uow.save_project_with_events(saved, vec![vis_evt.into()])
        .await
        .unwrap();
    assert!(!checker
        .check(Subject::wildcard(), Permission::Read, res)
        .await
        .unwrap());
}
