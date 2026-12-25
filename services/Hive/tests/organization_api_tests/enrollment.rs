use hive_application::usecase::directory_enrollment::DirectoryEnrollmentCoordinator;
use hive_domain::port::repository::{
    directory_enrollment::{
        DirectoryEnrollmentRepository, EnrollmentError, EnrollmentPhase, EnrollmentRequest,
        IamFenceAcknowledgement,
    },
    WorkAdministrationRepository,
};
use hive_domain::port::service::directory_enrollment::IamEnrollmentFence;
use hive_infra::repository::work_administration::WriterAdministration;
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serial_test::serial;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use super::{
    common::{self, BrowserRequest as _, PLATFORM_ISSUER},
    create_scoped_role_test_organization, insert_qualified_oracle_member, setup_test_server,
    with_organization_oracle_cleanup, Permission, ResourceRef, StatusCode,
};

#[tokio::test]
#[serial]
async fn enrollment_reserves_known_local_and_records_only_exact_iam_ack() {
    let (fixture, url, client, _) = setup_test_server().await.unwrap();
    with_organization_oracle_cleanup(&fixture, async {
        let owner = Uuid::new_v4();
        let other_owner = Uuid::new_v4();
        let tested = create_scoped_role_test_organization(&client, &url, &owner, "enrolled").await;
        let local =
            create_scoped_role_test_organization(&client, &url, &other_owner, "local").await;
        let actor = PrincipalRef::new(PLATFORM_ISSUER, owner).unwrap();
        let other_actor = PrincipalRef::new(PLATFORM_ISSUER, other_owner).unwrap();
        let foreign = PrincipalRef::new("https://different.example/iam", owner).unwrap();
        let db = fixture.db();
        let writer = WriterAdministration(db.clone());
        let request = EnrollmentRequest {
            organization_id: tested.id,
            enrollment_id: Uuid::new_v4(),
            profile_id: Uuid::new_v4(),
            binding_id: Uuid::new_v4(),
            expected_revision: 0,
        };
        assert!(writer.local_admin(tested.id, &actor).await.unwrap());
        let not_initial = EnrollmentRequest {
            expected_revision: 1,
            ..request
        };
        assert_eq!(
            writer.reserve_enrollment(&actor, not_initial).await,
            Err(EnrollmentError::Conflict)
        );
        assert_eq!(
            writer_state(db.as_ref(), tested.id).await,
            (Some(false), None)
        );
        assert_eq!(
            writer.reserve_enrollment(&foreign, request).await,
            Err(EnrollmentError::Denied)
        );
        let foreign_member = insert_qualified_oracle_member(
            db.as_ref(),
            tested.id,
            owner,
            &foreign.issuer,
            "active",
        )
        .await;
        assert_eq!(
            writer.reserve_enrollment(&foreign, request).await,
            Err(EnrollmentError::Denied)
        );
        let unrelated = EnrollmentRequest {
            organization_id: local.id,
            ..request
        };
        assert_eq!(
            writer.reserve_enrollment(&actor, unrelated).await,
            Err(EnrollmentError::Denied)
        );
        let reserved = writer.reserve_enrollment(&actor, request).await.unwrap();
        assert_eq!(reserved.phase, EnrollmentPhase::Reserved);
        assert_eq!(reserved.fence.organization_id, request.organization_id);
        assert_eq!(reserved.fence.enrollment_id, request.enrollment_id);
        assert!(!writer.local_admin(tested.id, &actor).await.unwrap());
        assert!(writer.local_admin(local.id, &other_actor).await.unwrap());
        assert_eq!(
            writer_state(db.as_ref(), tested.id).await,
            (None, Some("reserved".into()))
        );
        assert_eq!(
            writer_state(db.as_ref(), local.id).await,
            (Some(false), None)
        );
        let peer = Arc::new(WriterAdministration(db.clone()));
        assert_eq!(peer.reserve_enrollment(&actor, request).await, Ok(reserved));
        grant_owner_role(db.as_ref(), tested.id, foreign_member.id).await;
        assert_eq!(
            peer.reserve_enrollment(&foreign, request).await,
            Err(EnrollmentError::Conflict)
        );
        assert_changed_intents_refused(&writer, &actor, request).await;
        assert_wrong_echoes_refused(&peer, reserved.fence, local.id).await;
        assert_eq!(peer.reserve_enrollment(&actor, request).await, Ok(reserved));
        assert_nonlocal_refusals(db.as_ref(), &peer, &other_actor, unrelated).await;
        assert_ack_survives_revocation(db.as_ref(), &peer, &actor, request, reserved.fence).await;
    })
    .await;
}

async fn grant_owner_role(db: &impl ConnectionTrait, org: Uuid, member: Uuid) {
    let rows = db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO organization_member_role_permissions(id,member_id,role_permission_id,created_at)
         SELECT $1,$2,id,now() FROM role_permissions
         WHERE organization_id=$3 AND permission_id='owner' AND resource_id='organization'",
        [Uuid::new_v4().into(), member.into(), org.into()],
    ))
    .await
    .unwrap();
    assert_eq!(rows.rows_affected(), 1);
}

async fn assert_changed_intents_refused(
    writer: &WriterAdministration,
    actor: &PrincipalRef,
    original: EnrollmentRequest,
) {
    for changed in [
        EnrollmentRequest {
            enrollment_id: Uuid::new_v4(),
            ..original
        },
        EnrollmentRequest {
            profile_id: Uuid::new_v4(),
            ..original
        },
        EnrollmentRequest {
            binding_id: Uuid::new_v4(),
            ..original
        },
        EnrollmentRequest {
            expected_revision: 1,
            ..original
        },
    ] {
        assert_eq!(
            writer.reserve_enrollment(actor, changed).await,
            Err(EnrollmentError::Conflict)
        );
    }
}

async fn assert_wrong_echoes_refused(
    writer: &WriterAdministration,
    ack: IamFenceAcknowledgement,
    other_org: Uuid,
) {
    let wrong_org = IamFenceAcknowledgement {
        organization_id: other_org,
        ..ack
    };
    assert_eq!(
        writer.acknowledge_iam_fence(wrong_org).await,
        Err(EnrollmentError::Denied)
    );
    let mut changed = ack.intent_fingerprint;
    changed[0] ^= 1;
    for wrong in [
        IamFenceAcknowledgement {
            enrollment_id: Uuid::new_v4(),
            ..ack
        },
        IamFenceAcknowledgement {
            intent_fingerprint: changed,
            ..ack
        },
    ] {
        assert_eq!(
            writer.acknowledge_iam_fence(wrong).await,
            Err(EnrollmentError::Conflict)
        );
    }
}

async fn assert_nonlocal_refusals(
    db: &impl ConnectionTrait,
    writer: &WriterAdministration,
    actor: &PrincipalRef,
    request: EnrollmentRequest,
) {
    for state in [None, Some(true)] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE organizations SET directory_managed=$1 WHERE id=$2",
            [state.into(), request.organization_id.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            writer.reserve_enrollment(actor, request).await,
            Err(EnrollmentError::Denied)
        );
        assert_eq!(
            writer_state(db, request.organization_id).await,
            (state, None)
        );
    }
}

async fn assert_ack_survives_revocation(
    db: &impl ConnectionTrait,
    writer: &Arc<WriterAdministration>,
    actor: &PrincipalRef,
    request: EnrollmentRequest,
    ack: IamFenceAcknowledgement,
) {
    let updated = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE organization_members SET status='suspended'
         WHERE organization_id=$1 AND issuer=$2 AND user_id=$3 AND status='active'",
            [
                request.organization_id.into(),
                actor.issuer.clone().into(),
                actor.subject.into(),
            ],
        ))
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    assert_eq!(
        writer.reserve_enrollment(actor, request).await,
        Err(EnrollmentError::Denied)
    );
    let recovered = writer
        .pending_iam_fence(request.organization_id)
        .await
        .unwrap();
    assert_eq!(recovered, Some(ack));
    let receipt = resume_exact_after_uncertain_reply(db, writer.clone(), recovered.unwrap()).await;
    assert_eq!(receipt.phase, EnrollmentPhase::IamFenced);
    assert_eq!(receipt.fence, ack);
    assert_eq!(writer.acknowledge_iam_fence(ack).await, Ok(receipt));
    assert_eq!(
        writer.pending_iam_fence(request.organization_id).await,
        Ok(None)
    );
    assert_eq!(
        writer_state(db, request.organization_id).await,
        (None, Some("iam_fenced".into()))
    );
}

struct CloseScript {
    expected: IamFenceAcknowledgement,
    replies: Mutex<std::vec::IntoIter<Result<IamFenceAcknowledgement, EnrollmentError>>>,
}

#[async_trait::async_trait]
impl IamEnrollmentFence for CloseScript {
    async fn confirmed_link(
        &self,
        _: hive_domain::port::directory::LinkLookup,
    ) -> Result<Option<hive_domain::port::directory::LinkEvidence>, EnrollmentError> {
        Err(EnrollmentError::Denied)
    }

    async fn close_s01(
        &self,
        intent: IamFenceAcknowledgement,
    ) -> Result<IamFenceAcknowledgement, EnrollmentError> {
        assert_eq!(intent, self.expected);
        self.replies
            .lock()
            .unwrap()
            .next()
            .expect("only Reserved sends")
    }
}

async fn resume_exact_after_uncertain_reply(
    db: &impl ConnectionTrait,
    writer: Arc<WriterAdministration>,
    expected: IamFenceAcknowledgement,
) -> hive_domain::port::repository::directory_enrollment::EnrollmentReceipt {
    let wrong = IamFenceAcknowledgement {
        enrollment_id: Uuid::new_v4(),
        ..expected
    };
    let replies = vec![Err(EnrollmentError::Unavailable), Ok(wrong), Ok(expected)];
    let coordinator = DirectoryEnrollmentCoordinator::new(
        writer,
        Arc::new(CloseScript {
            expected,
            replies: Mutex::new(replies.into_iter()),
        }),
    );
    assert_eq!(
        coordinator.resume(wrong).await,
        Err(EnrollmentError::Conflict)
    );
    for reason in [EnrollmentError::Unavailable, EnrollmentError::Conflict] {
        assert_eq!(coordinator.resume(expected).await, Err(reason));
        assert_eq!(
            writer_state(db, expected.organization_id).await,
            (None, Some("reserved".into()))
        );
    }
    let receipt = coordinator.resume(expected).await.unwrap();
    assert_eq!(coordinator.resume(expected).await, Ok(receipt));
    receipt
}

async fn writer_state(db: &impl ConnectionTrait, org: Uuid) -> (Option<bool>, Option<String>) {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT a.directory_managed,e.phase FROM organizations a LEFT JOIN hive_directory_enrollments e
         ON e.organization_id=a.id WHERE a.id=$1",
        [org.into()],
    ))
    .await
    .unwrap()
    .unwrap();
    (
        row.try_get("", "directory_managed").unwrap(),
        row.try_get("", "phase").unwrap(),
    )
}

#[tokio::test]
#[serial]
async fn both_pending_enrollment_phases_refuse_deletion_without_writer_effects() {
    let (fixture, url, client, openfga) = setup_test_server().await.unwrap();
    with_organization_oracle_cleanup(&fixture, async {
        let owner = Uuid::new_v4();
        let org = create_scoped_role_test_organization(&client, &url, &owner, "pending").await;
        let db = fixture.db();
        let writer = WriterAdministration(db.clone());
        let actor = PrincipalRef::new(PLATFORM_ISSUER, owner).unwrap();
        let request = EnrollmentRequest {
            organization_id: org.id,
            enrollment_id: Uuid::new_v4(),
            profile_id: Uuid::new_v4(),
            binding_id: Uuid::new_v4(),
            expected_revision: 0,
        };
        let reserved = writer.reserve_enrollment(&actor, request).await.unwrap();
        openfga
            .allow(
                common::browser_subject(owner),
                Permission::Owner,
                ResourceRef::new("organization", org.id),
            )
            .await
            .unwrap();
        let before = deletion_state(db.as_ref(), org.id).await;
        assert!(before.0 && before.1 > 0 && before.2 > 0);
        for phase in ["reserved", "iam_fenced"] {
            if phase == "iam_fenced" {
                writer.acknowledge_iam_fence(reserved.fence).await.unwrap();
            }
            let response = client
                .delete(format!("{url}/api/organizations/{}", org.id))
                .browser_as(owner)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body: serde_json::Value = response.json().await.unwrap();
            assert_eq!(body["error_type"], "conflict");
            assert_eq!(
                body["message"],
                "Organization cannot be deleted while directory enrollment is pending."
            );
            assert!(body["details"].is_null());
            assert_eq!(
                writer_state(db.as_ref(), org.id).await,
                (None, Some(phase.into()))
            );
            assert_eq!(deletion_state(db.as_ref(), org.id).await, before);
        }
    })
    .await;
}

async fn deletion_state(db: &impl ConnectionTrait, org: Uuid) -> (bool, i64, i64, i64) {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM organizations WHERE id=$1) AS org_exists,
                (SELECT count(*) FROM organization_members WHERE organization_id=$1) AS members,
                (SELECT count(*) FROM organization_member_role_permissions g
                  JOIN organization_members m ON m.id=g.member_id WHERE m.organization_id=$1) AS grants,
                (SELECT count(*) FROM rustycog_outbox_events WHERE aggregate_id=$1) AS events",
            [org.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    (
        row.try_get("", "org_exists").unwrap(),
        row.try_get("", "members").unwrap(),
        row.try_get("", "grants").unwrap(),
        row.try_get("", "events").unwrap(),
    )
}
