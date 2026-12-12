//! Real IAM PostgreSQL writer, without a listener or a provider.
mod common;
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use std::{collections::BTreeMap, sync::Arc};

use iam_application::{
    command::work_connection::{
        apply_work_connection, work_connection_receipt, WorkConnectionChange,
    },
    usecase::work_connection::WorkConnectionTarget,
};
use iam_configuration::{
    AppConfig, IdpConnectorConfig, WorkConnectionConfig, WorkConnectionVersion, WorkProtocol,
};
use iam_domain::{
    entity::work_connection::{
        Administration, ApprovedSlot, Fact, Operation, Receipt, Refusal, Registration, TestOutcome,
    },
    port::repository::work_connection::{Mutation, WorkConnectionRepository, WriteError},
};
use iam_infra::repository::SeaOrmWorkConnectionRepository;
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serial_test::serial;
use uuid::Uuid;

const CREATE: Mutation<'static> = Mutation::Create { label: "Research" };
const DRAFT: Mutation<'static> = Mutation::Draft {
    label: "Operations",
    configuration_version: 2,
};

fn registration(seed: u8) -> Registration {
    Registration {
        organization_id: Uuid::new_v4(),
        connection_id: Uuid::new_v4(),
        registration_id: Uuid::new_v4(),
        authority_id: Uuid::new_v4(),
        authority_fingerprint: [seed; 32],
        issuer_fingerprint: [seed + 1; 32],
        slug_fingerprint: [seed + 2; 32],
    }
}

fn operation(version: Option<u64>) -> Operation {
    Operation {
        id: Uuid::new_v4(),
        correlation_id: Uuid::new_v4(),
        expected_version: version,
    }
}

const fn admin(principal: &PrincipalRef, registration: Registration) -> Administration<'_> {
    Administration::Current {
        organization_id: registration.organization_id,
        principal,
    }
}

async fn database() -> common::TestFixture {
    common::prepare_primary_fixture().await.unwrap();
    Box::pin(common::TestFixture::new(Arc::new(
        common::IAMRustyTestDescriptor,
    )))
    .await
    .expect("migrated IAM PostgreSQL fixture")
}

fn refused(result: &Result<Receipt, WriteError>, expected: Refusal) {
    assert_eq!(result.as_ref().err(), Some(&WriteError::Refused(expected)));
}

async fn history(db: &DatabaseConnection, connection: Uuid) -> Vec<serde_json::Value> {
    db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT audit::text AS fact FROM iam_work_connection_audit
         WHERE connection_id=$1 ORDER BY version",
        [connection.into()],
    ))
    .await
    .unwrap()
    .iter()
    .map(|row| serde_json::from_str(&row.try_get::<String>("", "fact").unwrap()).unwrap())
    .collect()
}

fn configure_registry(config: &mut AppConfig) -> WorkConnectionTarget {
    let origin = "https://platform.example";
    config.jwt.public_base_url = origin.into();
    config.jwt.issuer = config.jwt.platform_issuer();
    config.jwt.jwks_url = Some(format!("{origin}/iam/.well-known/jwks.json"));
    config.auth.jwt.platform_issuer = Some(config.jwt.issuer.clone());
    config.auth.jwt.jwks_url.clone_from(&config.jwt.jwks_url);
    for connector in &mut config.idp.connectors {
        for uri in &mut connector.redirect_uris {
            *uri = format!("{origin}{}", url::Url::parse(uri).unwrap().path());
        }
    }
    config.idp.connectors.push(IdpConnectorConfig {
        id: "research".into(),
        base_url: "https://connect.example/oauth-connect/research".into(),
        hmac_secret: "test-only-fixture".into(),
        pkce_supported: true,
        redirect_uris: ["callback", "signup-callback", "test-callback"]
            .map(|path| format!("{origin}/iam/api/auth/research/{path}"))
            .into(),
    });
    let target = WorkConnectionTarget {
        organization_id: Uuid::new_v4(),
        registration_id: Uuid::new_v4(),
        connection_id: Uuid::new_v4(),
    };
    config.work_connections = vec![WorkConnectionConfig {
        organization_id: target.organization_id,
        registration_id: target.registration_id,
        connection_id: target.connection_id,
        authority_id: Uuid::new_v4(),
        slug: "research".into(),
        protocol: WorkProtocol::Oidc,
        issuer: "https://issuer.example/research".into(),
        namespace: "directory-a".into(),
        client_id: "iam-research".into(),
        default_version: 1,
        versions: [1_u8, 2]
            .map(|n| WorkConnectionVersion {
                version: u64::from(n),
                approved_fingerprint: [n; 32],
                deployed_fingerprint: [n; 32],
            })
            .into(),
    }];
    target
}

async fn registry_app(config: AppConfig) -> iam_setup::app::IAMRustyApp {
    Box::pin(iam_setup::app::build_app_state_with_event_publisher(
        config,
        common::mock_publisher(Arc::new(common::MockEventPublisher::new())),
        readiness::ComponentStatus::Injected,
        None,
    ))
    .await
    .expect("compose the complete IAM command registry on the fixture writer")
}

#[tokio::test]
#[serial]
async fn full_registry_recovers_only_the_exact_committed_draft_after_material_retirement() {
    let fixture = database().await;
    let mut config = common::fixture_config(&fixture).unwrap();
    let _keys = common::create_fixture_pem_files(&mut config).unwrap();
    let target = configure_registry(&mut config);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let authorized = || Administration::Current {
        organization_id: target.organization_id,
        principal: &actor,
    };
    let draft = |label: &str| WorkConnectionChange::Draft {
        label: label.to_owned(),
        configuration_version: 2,
    };
    let op = operation(Some(1));
    let original = {
        let app = registry_app(config.clone()).await;
        let commands = app.state().command_service;
        let create = WorkConnectionChange::Create {
            label: "Initial".into(),
        };
        apply_work_connection(&commands, authorized(), target, operation(None), create)
            .await
            .unwrap();
        apply_work_connection(&commands, authorized(), target, op, draft("Replacement"))
            .await
            .unwrap()
    };
    assert_eq!(original.fact, Fact::Drafted);
    assert_eq!(original.version, 2);
    config.work_connections[0]
        .versions
        .retain(|v| v.version == 1);
    let app = registry_app(config).await;
    let commands = app.state().command_service;
    let retry = Operation {
        correlation_id: Uuid::new_v4(),
        ..op
    };
    let replay = |auth, label| apply_work_connection(&commands, auth, target, retry, draft(label));
    assert_eq!(
        replay(Administration::Denied, "Replacement")
            .await
            .unwrap_err()
            .code(),
        "work_connection_forbidden"
    );
    assert_eq!(replay(authorized(), "Replacement").await.unwrap(), original);
    assert_eq!(
        replay(authorized(), "Changed").await.unwrap_err().code(),
        "work_connection_conflict"
    );
    assert_eq!(
        work_connection_receipt(&commands, authorized(), target, op.id)
            .await
            .unwrap(),
        Some(original)
    );
    let fresh = operation(Some(2));
    let result = apply_work_connection(&commands, authorized(), target, fresh, draft("New")).await;
    assert_eq!(result.unwrap_err().code(), "work_connection_invalid");
    assert!(
        work_connection_receipt(&commands, authorized(), target, fresh.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(history(&fixture.db(), target.connection_id).await.len(), 2);
}

#[tokio::test]
#[serial]
async fn different_registrations_cannot_both_claim_an_absent_connection() {
    let fixture = database().await;
    let db = fixture.db();
    let first = SeaOrmWorkConnectionRepository::new(db.clone());
    let second = SeaOrmWorkConnectionRepository::new(Arc::new(
        writer_barrier::independent_writer(&db).await,
    ));
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let left = ApprovedSlot {
        registration: registration(60),
        default_version: 1,
        versions: &versions,
    };
    let id = left.registration.connection_id;
    let right = ApprovedSlot {
        registration: Registration {
            connection_id: id,
            organization_id: left.registration.organization_id,
            ..registration(65)
        },
        ..left
    };
    let observer = writer_barrier::independent_writer(&db).await;
    let lock = observer.begin().await.unwrap();
    let holder: i32 = lock
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid,
             pg_advisory_xact_lock(hashtext('iam.work.connection'),hashtext($1::uuid::text))",
            [id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let release = async {
        writer_barrier::wait_for_blocked(&observer, holder, 2).await;
        lock.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(
        first.apply(
            left,
            admin(&principal, left.registration),
            operation(None),
            CREATE
        ),
        second.apply(
            right,
            admin(&principal, right.registration),
            operation(None),
            CREATE
        ),
        release
    );
    assert!(matches!(
        (a, b),
        (Ok(_), Err(WriteError::Refused(Refusal::WrongRegistration)))
            | (Err(WriteError::Refused(Refusal::WrongRegistration)), Ok(_))
    ));
    assert_eq!(history(&db, id).await.len(), 1);
}

#[tokio::test]
#[serial]
async fn replicas_serialize_creation_replay_and_competing_cas_writes() {
    let fixture = database().await;
    let db = fixture.db();
    let first = SeaOrmWorkConnectionRepository::new(db.clone());
    let other = SeaOrmWorkConnectionRepository::new(Arc::new(
        writer_barrier::independent_writer(&db).await,
    ));
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(10),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    let create = operation(None);
    let (a, b) = tokio::join!(
        first.apply(slot, auth, create, CREATE),
        other.apply(slot, auth, create, CREATE)
    );
    let created = a.unwrap().audit;
    assert_eq!(b.unwrap().audit, created);
    assert_eq!(created.version, 1);
    let id = slot.registration.connection_id;
    let observer = writer_barrier::independent_writer(&db).await;
    let lock = observer.begin().await.unwrap();
    let holder: i32 = lock
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid FROM iam_work_connections
             WHERE connection_id=$1 FOR UPDATE",
            [id.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    let release = async {
        writer_barrier::wait_for_blocked(&observer, holder, 2).await;
        lock.commit().await.unwrap();
    };
    let (left, right, ()) = tokio::join!(
        first.apply(slot, auth, operation(Some(1)), DRAFT),
        other.apply(slot, auth, operation(Some(1)), DRAFT),
        release
    );
    let (winner, loser) = if left.is_ok() {
        (left, right)
    } else {
        (right, left)
    };
    assert_eq!(winner.unwrap().audit.version, 2);
    refused(&loser, Refusal::StaleVersion);
    let retry = Operation {
        correlation_id: Uuid::new_v4(),
        ..create
    };
    assert_eq!(
        other.apply(slot, auth, retry, CREATE).await.unwrap().audit,
        created
    );
    refused(
        &first
            .apply(slot, auth, create, Mutation::Create { label: "Other" })
            .await,
        Refusal::OperationConflict,
    );
    let audit = history(&db, id).await;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1]["revision"], 2);
    let text = serde_json::to_string(&audit).unwrap();
    let subject = principal.subject.to_string();
    for private in [
        "Research",
        "Operations",
        "platform.example",
        subject.as_str(),
    ] {
        assert!(!text.contains(private));
    }
}

const fn collisions(original: Registration, other: Registration) -> [Registration; 6] {
    [
        Registration {
            registration_id: original.registration_id,
            ..other
        },
        Registration {
            authority_id: original.authority_id,
            ..other
        },
        Registration {
            connection_id: original.connection_id,
            ..other
        },
        Registration {
            authority_fingerprint: original.authority_fingerprint,
            ..other
        },
        Registration {
            slug_fingerprint: original.slug_fingerprint,
            ..other
        },
        Registration {
            issuer_fingerprint: original.issuer_fingerprint,
            ..other
        },
    ]
}

#[tokio::test]
#[serial]
async fn revocation_preserves_reservations_and_receipts_remain_actor_scoped() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32])]);
    let original = registration(20);
    let slot = ApprovedSlot {
        registration: original,
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, original);
    let create = operation(None);
    let created = writer.apply(slot, auth, create, CREATE).await.unwrap();
    writer
        .apply(slot, auth, operation(Some(1)), Mutation::Revoke)
        .await
        .unwrap();
    let recovered = writer
        .receipt(original, auth, create.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered.audit, created.audit);
    let stranger = PrincipalRef::new("https://other.example", principal.subject).unwrap();
    let foreign = registration(30);
    for denied in [
        Administration::Denied,
        admin(&principal, foreign),
        admin(&stranger, original),
    ] {
        assert!(writer.receipt(original, denied, create.id).await.is_err());
    }
    refused(
        &writer
            .apply(
                slot,
                auth,
                operation(Some(2)),
                Mutation::Test { revision: 1 },
            )
            .await,
        Refusal::Revoked,
    );
    for registration in collisions(original, foreign) {
        let changed = ApprovedSlot {
            registration,
            ..slot
        };
        let authorized = admin(&principal, registration);
        refused(
            &writer
                .apply(changed, authorized, operation(None), CREATE)
                .await,
            Refusal::WrongRegistration,
        );
    }
    let other = ApprovedSlot {
        registration: foreign,
        ..slot
    };
    let other_auth = admin(&principal, foreign);
    refused(
        &writer.apply(other, other_auth, create, CREATE).await,
        Refusal::OperationConflict,
    );
    writer
        .apply(other, other_auth, operation(None), CREATE)
        .await
        .unwrap();
    assert!(writer
        .receipt(foreign, other_auth, create.id)
        .await
        .unwrap()
        .is_none());
    assert_eq!(history(&db, original.connection_id).await.len(), 2);
    assert_eq!(history(&db, foreign.connection_id).await.len(), 1);
}

// Arrange the private IAM exchange result directly. This proves writer
// consumption only, not a browser round trip or provider verification.
async fn stage_result(db: &DatabaseConnection, test: Uuid, passed: bool) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iam_work_connection_test_results(test_id, passed) VALUES ($1,$2)",
        [test.into(), passed.into()],
    ))
    .await
    .unwrap();
}

#[tokio::test]
#[serial]
async fn failed_append_rolls_back_reservation_and_never_rebinds_material() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let registration = registration(50);
    let auth = admin(&principal, registration);
    let versions = BTreeMap::from([(1, [1; 32]), (u64::MAX, [3; 32])]);
    let slot = ApprovedSlot {
        registration,
        default_version: 1,
        versions: &versions,
    };
    let create = operation(None);
    // The operator version passes domain admission but exceeds PostgreSQL
    // BIGINT when pinning material, after the reservation insert.
    let oversized = ApprovedSlot {
        default_version: u64::MAX,
        ..slot
    };
    refused(
        &writer.apply(oversized, auth, create, CREATE).await,
        Refusal::Exhausted,
    );
    assert!(writer
        .receipt(registration, auth, create.id)
        .await
        .unwrap()
        .is_none());
    writer.apply(slot, auth, create, CREATE).await.unwrap();
    let replacement = BTreeMap::from([(1, [9; 32])]);
    let drifted = ApprovedSlot {
        versions: &replacement,
        ..slot
    };
    let draft = Mutation::Draft {
        label: "New label",
        configuration_version: 1,
    };
    let op = operation(Some(1));
    refused(
        &writer.apply(drifted, auth, op, draft).await,
        Refusal::InvalidConfiguration,
    );
    assert!(writer
        .receipt(registration, auth, op.id)
        .await
        .unwrap()
        .is_none());
    let accepted = writer.apply(slot, auth, op, draft).await.unwrap();
    assert_eq!(accepted.audit.version, 2);
    let tamper = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE iam_work_connection_history SET activated=true WHERE operation_id=$1",
            [op.id.into()],
        ))
        .await;
    assert!(tamper.is_err());
    assert_eq!(history(&db, registration.connection_id).await.len(), 2);
}

#[tokio::test]
#[serial]
async fn inconsistent_latest_snapshot_fails_closed_without_a_new_version() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(70),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    // Append a malformed fixture row without disabling journal immutability.
    let id = slot.registration.connection_id;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iam_work_connection_history
         (connection_id, version, revision, operation_id, activated, policy, receipt, checksum)
         SELECT connection_id, 2, revision, $2, false, policy, receipt, $3
         FROM iam_work_connection_history WHERE connection_id=$1 AND version=1",
        [id.into(), Uuid::new_v4().into(), vec![0_u8; 32].into()],
    ))
    .await
    .unwrap();
    let result = writer.apply(slot, auth, operation(Some(2)), DRAFT).await;
    assert_eq!(result.err(), Some(WriteError::Unavailable));
    assert_eq!(history(&db, id).await.len(), 2);
}

#[tokio::test]
#[serial]
async fn finish_needs_stored_evidence_and_rollback_uses_only_the_activated_revision() {
    let fixture = database().await;
    let db = fixture.db();
    let writer = SeaOrmWorkConnectionRepository::new(db.clone());
    let principal = PrincipalRef::new("https://platform.example", Uuid::new_v4()).unwrap();
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let slot = ApprovedSlot {
        registration: registration(40),
        default_version: 1,
        versions: &versions,
    };
    let auth = admin(&principal, slot.registration);
    let apply = |version, action| writer.apply(slot, auth, operation(Some(version)), action);
    writer
        .apply(slot, auth, operation(None), CREATE)
        .await
        .unwrap();
    let start = operation(Some(1));
    let test = Mutation::Test { revision: 1 };
    let started = writer.apply(slot, auth, start, test).await.unwrap();
    let Fact::TestStarted { test_id, .. } = started.audit.fact else {
        panic!("missing Test ID")
    };
    assert_eq!(
        writer.apply(slot, auth, start, test).await.unwrap().audit,
        started.audit
    );
    let finish = Mutation::Finish { test_id };
    refused(&apply(2, finish).await, Refusal::InvalidTest);
    stage_result(&db, test_id, true).await;
    let other = PrincipalRef::new("https://other.example", principal.subject).unwrap();
    refused(
        &writer
            .apply(
                slot,
                admin(&other, slot.registration),
                operation(Some(2)),
                finish,
            )
            .await,
        Refusal::InvalidTest,
    );
    let finish_op = operation(Some(2));
    let verified = writer.apply(slot, auth, finish_op, finish).await.unwrap();
    assert_eq!(verified.audit.fact, Fact::TestFinished(TestOutcome::Passed));
    refused(&apply(3, finish).await, Refusal::InvalidTest);
    let enabled = apply(3, Mutation::Enable { revision: 1 }).await.unwrap();
    assert_eq!(enabled.audit.generation, 1);
    let replay = writer.apply(slot, auth, finish_op, finish).await.unwrap();
    assert_eq!(replay.audit, verified.audit);
    assert_eq!(history(&db, slot.registration.connection_id).await.len(), 4);
    apply(4, DRAFT).await.unwrap();
    let second = apply(5, Mutation::Test { revision: 2 }).await.unwrap();
    let Fact::TestStarted { test_id, .. } = second.audit.fact else {
        panic!("missing replacement Test ID")
    };
    refused(
        &apply(6, Mutation::Finish { test_id }).await,
        Refusal::InvalidTest,
    );
    assert_eq!(history(&db, slot.registration.connection_id).await.len(), 6);
    stage_result(&db, test_id, false).await;
    let failed = apply(6, Mutation::Finish { test_id }).await.unwrap();
    assert_eq!(failed.audit.fact, Fact::TestFinished(TestOutcome::Failed));
    assert_eq!(failed.audit.previous_active_revision, Some(1));
    refused(
        &apply(7, Mutation::Enable { revision: 2 }).await,
        Refusal::NotVerified,
    );
    apply(7, DRAFT).await.unwrap();
    refused(
        &apply(8, Mutation::Rollback { revision: 2 }).await,
        Refusal::WrongRevision,
    );
    let rollback = apply(8, Mutation::Rollback { revision: 1 }).await.unwrap();
    assert_eq!(rollback.audit.revision, 4);
    assert_eq!(rollback.audit.generation, 1);
    refused(
        &apply(9, Mutation::Enable { revision: 4 }).await,
        Refusal::NotVerified,
    );
    let suspended = apply(9, Mutation::Suspend).await.unwrap();
    assert_eq!(suspended.audit.generation, 2);
    assert_eq!(
        history(&db, slot.registration.connection_id).await.len(),
        10
    );
}
