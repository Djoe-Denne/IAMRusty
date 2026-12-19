use super::{
    admin, database, history, operation, refused, registration, writer_barrier, ApprovedSlot, Fact,
    Mutation, PrincipalRef, Refusal, SeaOrmOAuthTransactionWriteRepository,
    SeaOrmWorkConnectionRepository, WorkConnectionCatalogue, WorkConnectionRepository,
    WorkConnectionUseCase, WorkConnectionUseCaseImpl, WriteError, CREATE, DRAFT,
};
use iam_domain::entity::{
    oauth_transaction::{
        BeginOAuthTransaction, OAuthOperation, OAuthTransaction, OAuthTransactionError,
    },
    provider::Provider,
};
use iam_domain::port::directory_enrollment::{CloseS01, DirectoryEnrollmentFence};
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use serial_test::serial;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn enrollment_close_wins_against_admitted_draft_without_fencing_another_org() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let closer = SeaOrmWorkConnectionRepository::new(Arc::new(
        writer_barrier::independent_writer(&db).await,
    ));
    let observer = writer_barrier::independent_writer(&db).await;
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let affected = ApprovedSlot {
        registration: registration(135),
        default_version: 1,
        versions: &versions,
    };
    let local = ApprovedSlot {
        registration: registration(145),
        ..affected
    };
    let org = affected.registration.organization_id;
    let authority = admin(&principal, affected.registration);
    let created = operation(None);
    writer
        .apply(affected, authority, created, CREATE)
        .await
        .unwrap();
    let original = history(&db, affected.registration.connection_id).await;
    assert_eq!(original.len(), 1);
    let draft = operation(Some(1));
    let enrollment = Uuid::new_v4();
    let intent = [7; 32];

    // Pause the real close on its INSERT after it holds the organization
    // fence. A successful mutation in another org remains possible.
    let barrier = observer.begin().await.unwrap();
    barrier
        .execute_unprepared("LOCK TABLE iam_work_administration_closures IN SHARE MODE")
        .await
        .unwrap();
    let holder = barrier
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let write = async {
        writer_barrier::wait_for_blocked(&observer, holder, 1).await;
        writer.apply(affected, authority, draft, DRAFT).await
    };
    let release = async {
        writer_barrier::wait_for_blocked(&observer, holder, 2).await;
        tokio::time::timeout(
            Duration::from_secs(5),
            closer.apply(
                local,
                admin(&principal, local.registration),
                operation(None),
                CREATE,
            ),
        )
        .await
        .expect("an unrelated organization must not wait on this close")
        .expect("an unrelated organization can still create a draft");
        barrier.commit().await.unwrap();
    };
    let close = CloseS01 {
        organization_id: org,
        enrollment_id: enrollment,
        intent_fingerprint: intent,
    };
    let (closed, proposed, ()) = tokio::join!(closer.close_s01(close), write, release);
    assert_eq!(closed, Ok(close));
    refused(&proposed, Refusal::Unauthorized);
    assert_eq!(
        history(&db, affected.registration.connection_id).await,
        original
    );
    assert_eq!(
        history(&db, local.registration.connection_id).await.len(),
        1
    );
    assert_eq!(
        writer
            .receipt(affected.registration, authority, created.id)
            .await
            .err(),
        Some(WriteError::Refused(Refusal::Unauthorized))
    );
    assert_exact_close(&writer, org, enrollment, intent).await;
}

async fn assert_exact_close(
    writer: &SeaOrmWorkConnectionRepository,
    org: Uuid,
    operation: Uuid,
    intent: [u8; 32],
) {
    writer
        .close_administration_for_enrollment(org, operation, intent)
        .await
        .unwrap();
    let mut different_intent = intent;
    different_intent[0] ^= 1;
    for (other_operation, other_intent) in [(operation, different_intent), (Uuid::new_v4(), intent)]
    {
        assert_eq!(
            writer
                .close_administration_for_enrollment(org, other_operation, other_intent)
                .await,
            Err(WriteError::Refused(Refusal::OperationConflict))
        );
    }
    writer
        .close_administration_for_enrollment(org, operation, intent)
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
async fn closure_denies_oauth_test_reservation_and_empty_catalogue_list() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = Arc::new(SeaOrmWorkConnectionRepository::new(db.clone()));
    let oauth = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
    let admin_api = WorkConnectionUseCaseImpl::new(
        Arc::new(WorkConnectionCatalogue::default()),
        writer.clone(),
    );
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let slot = ApprovedSlot {
        registration: registration(155),
        default_version: 1,
        versions: &versions,
    };
    let authority = admin(&principal, slot.registration);
    let before = admin_api.list(authority).await.unwrap();
    assert!(before.connections.is_empty() && before.registrations.is_empty());
    writer
        .apply(slot, authority, operation(None), CREATE)
        .await
        .unwrap();
    let pending = writer
        .apply(
            slot,
            authority,
            operation(Some(1)),
            Mutation::Test { revision: 1 },
        )
        .await
        .unwrap();
    let Fact::TestStarted { test_id, .. } = pending.audit.fact else {
        panic!("missing pending Test");
    };
    OAuthTransaction::begin(&oauth, oauth_test(test_id, 1))
        .await
        .unwrap();
    writer
        .close_administration_for_enrollment(
            slot.registration.organization_id,
            Uuid::new_v4(),
            [7; 32],
        )
        .await
        .unwrap();

    assert_eq!(
        admin_api.list(authority).await.err(),
        Some(WriteError::Refused(Refusal::Unauthorized)),
    );
    assert!(matches!(
        OAuthTransaction::begin(&oauth, oauth_test(test_id, 2)).await,
        Err(OAuthTransactionError::InvalidTransaction)
    ));
    let count: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS states FROM oauth_transactions WHERE state_hash IN ($1, $2)",
            [[1_u8; 32].to_vec().into(), [2_u8; 32].to_vec().into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "states")
        .unwrap();
    assert_eq!(count, 1, "only the pre-closure Test reservation may exist");
}

fn oauth_test(test_id: Uuid, seed: u8) -> BeginOAuthTransaction {
    BeginOAuthTransaction {
        nonce_hash: [seed; 32],
        state_hash: [seed; 32],
        browser_nonce_hash: [4; 32],
        browser_flow_hash: Some([5; 32]),
        provider: Provider::parse_slug("research").unwrap(),
        operation: OAuthOperation::Test { test_id },
        redirect_uri: "https://platform.example/iam/api/auth/research/test-callback".to_owned(),
        expires_at: chrono::Utc::now().timestamp() + 120,
        pkce_required: true,
    }
}

#[tokio::test]
#[serial]
async fn enrollment_close_times_out_while_the_organization_fence_is_held() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let observer = writer_barrier::independent_writer(&db).await;
    let holder = observer.begin().await.unwrap();
    let organization = Uuid::new_v4();
    let operation = Uuid::new_v4();
    let intent = [8; 32];
    holder
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_advisory_xact_lock_shared(hashtextextended('iam.work.enrollment:' || $1::uuid::text, 0))",
            [organization.into()],
        ))
        .await
        .unwrap();

    let result = tokio::time::timeout(
        Duration::from_secs(8),
        writer.close_administration_for_enrollment(organization, operation, intent),
    )
    .await
    .expect("database must bound the wait");
    assert_eq!(result, Err(WriteError::Unavailable));
    let row = holder
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM iam_work_administration_closures WHERE organization_id=$1) AS closed",
            [organization.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(!row.try_get::<bool>("", "closed").unwrap());
    holder.commit().await.unwrap();
    assert_exact_close(&writer, organization, operation, intent).await;
}
