//! Exercise the real decision transaction and competing delivery claims on PostgreSQL.
use super::{
    common::{ManifestoTestDescriptor, TestFixture, PLATFORM_ISSUER},
    ManifestoDomainEvent, MemberSource, OutboxEvents, OutboxRecorder, OwnerType, Project,
    ProjectAuthorizationUnitOfWork, ProjectAuthorizationUnitOfWorkImpl, ProjectCreatedEvent,
    ProjectMember, Projects, Visibility,
};
use manifesto_application::ApplicationError;
use manifesto_domain::{
    entity::project::{ProtectedContent, PROTECTED_LABEL},
    ProjectPublication, ProjectPublicationOutbox,
};
use manifesto_infra::repository::project_publication::ProjectPublicationWriter;
use rustycog::permission::PrincipalRef;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, PaginatorTrait, Statement,
};
use serial_test::serial;
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;

fn reservation() -> ProjectPublication {
    ProjectPublication {
        organization: Uuid::new_v4(),
        project: Uuid::new_v4(),
        record: Uuid::new_v4(),
        revision: 0,
        actor: PrincipalRef::new(PLATFORM_ISSUER, Uuid::new_v4()).unwrap(),
    }
}

async fn expire(db: &DatabaseConnection, record: Uuid) {
    let updated = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE manifesto_custody_deliveries SET due_at=clock_timestamp()-interval '1 second'
         WHERE record_id=$1",
            [record.into()],
        ))
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 1);
}

async fn create(
    uow: &ProjectAuthorizationUnitOfWorkImpl,
    write: &ProjectPublication,
    resource: &str,
) -> Result<(), ApplicationError> {
    let owner = write.actor.subject;
    let mut project = Project::builder()
        .name(PROTECTED_LABEL.to_owned())
        .owner_type(OwnerType::Organization)
        .owner_id(write.organization)
        .created_by(owner)
        .visibility(Visibility::Private)
        .build()
        .unwrap();
    project.id = write.project;
    project.protected = Some(ProtectedContent {
        record: write.record,
        revision: write.revision,
    });
    let mut member = ProjectMember::new(project.id, owner, MemberSource::Direct, Some(owner));
    member.is_owner = true;
    let event = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
        project.id,
        project.name.clone(),
        project.owner_type.as_str().to_owned(),
        project.owner_id,
        owner,
        project.visibility.as_str().to_owned(),
        project.created_at,
    ));
    uow.create_project_with_owner_permissions(project, member, &[resource], event.into())
        .await
        .map(|_| ())
}

#[tokio::test]
#[serial]
async fn expiry_and_rollback_cannot_publish_and_a_lost_commit_receipt_cannot_cancel() {
    let fixture = TestFixture::new(Arc::new(ManifestoTestDescriptor))
        .await
        .unwrap();
    let db = fixture.db();
    let outbox = ProjectPublicationWriter(db.clone());
    let uow = ProjectAuthorizationUnitOfWorkImpl::new(
        fixture.database.as_ref().unwrap().pool.clone(),
        OutboxRecorder::new(),
    );
    let abandoned = reservation();
    outbox.reserve_publication(&abandoned).await.unwrap();
    assert!(create(&uow, &abandoned, "missing-resource").await.is_err());
    assert!(outbox.due_publications().await.unwrap().is_empty());
    expire(&db, abandoned.record).await;
    assert!(matches!(
        create(&uow, &abandoned, "project").await,
        Err(ApplicationError::Conflict(_))
    ));
    assert!(Projects::find_by_id(abandoned.project)
        .one(db.as_ref())
        .await
        .unwrap()
        .is_none());
    assert_eq!(OutboxEvents::find().count(db.as_ref()).await.unwrap(), 0);
    let rejected = outbox.due_publications().await.unwrap();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].0.record, abandoned.record);
    assert!(!rejected[0].1);
    outbox
        .acknowledge_publication(abandoned.record, false)
        .await
        .unwrap();

    let committed = reservation();
    outbox.reserve_publication(&committed).await.unwrap();
    create(&uow, &committed, "project").await.unwrap();
    assert!(!outbox.discard_uncommitted(committed.record).await.unwrap());
    outbox
        .acknowledge_publication(committed.record, false)
        .await
        .unwrap();
    expire(&db, committed.record).await;
    let retry = outbox.due_publications().await.unwrap();
    assert_eq!(retry.len(), 1);
    assert!(retry[0].1);
    assert_eq!(retry[0].0.record, committed.record);
    assert_eq!(retry[0].0.actor, committed.actor);
    assert_eq!(OutboxEvents::find().count(db.as_ref()).await.unwrap(), 1);
    outbox
        .acknowledge_publication(committed.record, true)
        .await
        .unwrap();
    assert!(outbox.due_publications().await.unwrap().is_empty());
}

#[tokio::test]
#[serial]
async fn replicas_claim_disjoint_bounded_batches_and_leave_fresh_reservations_alone() {
    let fixture = TestFixture::new(Arc::new(ManifestoTestDescriptor))
        .await
        .unwrap();
    let db = fixture.db();
    let first = ProjectPublicationWriter(db.clone());
    let second = ProjectPublicationWriter(db.clone());
    let fresh = reservation();
    first.reserve_publication(&fresh).await.unwrap();
    let mut expected = BTreeSet::new();
    for _ in 0..9 {
        let write = reservation();
        first.reserve_publication(&write).await.unwrap();
        expire(&db, write.record).await;
        expected.insert(write.record);
    }
    let (a, b) = tokio::try_join!(first.due_publications(), second.due_publications()).unwrap();
    let rest = second.due_publications().await.unwrap();
    assert_eq!((a.len(), b.len(), rest.len()), (4, 4, 1));
    for (write, committed) in a.into_iter().chain(b).chain(rest) {
        assert!(!committed);
        assert!(expected.remove(&write.record));
    }
    assert!(expected.is_empty());
    assert!(first.due_publications().await.unwrap().is_empty());
    assert!(second.discard_uncommitted(fresh.record).await.unwrap());
}
