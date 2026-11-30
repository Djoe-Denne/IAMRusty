//! S8: actual PostgreSQL locks/rollback, not a mock SQL call sequence.
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "support/owned_task.rs"]
mod owned_task;
mod utils;
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use fixtures::DbFixtures;
use iam_domain::{
    entity::{password_reset_token::PasswordResetToken, token::RefreshToken},
    error::DomainError,
    port::{
        repository::AuthenticationSessionWriter,
        totp::{PasswordFactorProof, TotpError, TotpStore},
    },
};
use iam_infra::repository::{
    authentication_session::SeaOrmAuthenticationSessionWriter, entity::users, totp::SeaOrmTotpStore,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, EntityTrait, Statement};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

fn refresh(user: Uuid) -> RefreshToken {
    RefreshToken {
        auth_epoch: 0,
        id: Uuid::new_v4(),
        user_id: user,
        token: Uuid::new_v4().to_string(),
        is_valid: true,
        created_at: chrono::Utc::now(),
        expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
    }
}

async fn count(db: &sea_orm::DatabaseConnection, user: Uuid) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS count FROM refresh_tokens WHERE user_id = $1 AND is_valid",
        [user.into()],
    ))
    .await
    .expect("session read")
    .expect("count row")
    .try_get("", "count")
    .expect("count")
}

#[tokio::test]
#[serial]
async fn concurrent_password_mismatches_disable_only_the_current_password_binding() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        const OLD_HASH: &str = "previous-credential-proof";
        const CHANGED_HASH: &str = "signed-in-change-proof";
        const RECOVERED_HASH: &str = "verified-recovery-proof";

        let db = fixture.db();
        let user = DbFixtures::user()
            .username("concurrentpasswordmismatches")
            .password_hash(OLD_HASH)
            .commit(db.clone())
            .await
            .expect("user with a current password");
        let id = user.id();
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        for _ in 0..8 {
            writer.record_password_mismatch(id, OLD_HASH).await.unwrap();
        }

        let separate_pool = Arc::new(writer_barrier::independent_writer(db.as_ref()).await);
        let (held, holder) = writer_barrier::hold(&separate_pool, "users", id).await;
        let debits = [db.clone(), separate_pool.clone()].map(|pool| {
            owned_task::spawn(async move {
                SeaOrmAuthenticationSessionWriter::new(pool)
                    .record_password_mismatch(id, OLD_HASH)
                    .await
            })
        });
        writer_barrier::wait_for_blocked(db.as_ref(), holder, 2).await;
        held.commit().await.expect("release writer lock");
        for debit in debits {
            debit.await.unwrap().expect("record concurrent mismatch");
        }
        let current = || users::Entity::find_by_id(id).one(db.as_ref());
        let state = current().await.unwrap().unwrap();
        assert_eq!(state.password_failure_count, 10);
        assert!(state.password_sign_in_disabled);

        let totp = SeaOrmTotpStore::new(db.clone(), None).expect("password session writer");
        assert!(matches!(
            totp.issue_password_session(&refresh(id), OLD_HASH, PasswordFactorProof::NotEnrolled)
                .await,
            Err(TotpError::InvalidProof)
        ));
        assert_eq!(count(db.as_ref(), id).await, 0);
        writer
            .issue(refresh(id), Some(OLD_HASH.into()))
            .await
            .expect("the independent OAuth session writer does not use the password latch");

        writer
            .change_password(id, Some(OLD_HASH.into()), CHANGED_HASH.into())
            .await
            .expect("signed-in change keeps the latch");
        assert!(current().await.unwrap().unwrap().password_sign_in_disabled);

        let proof = DbFixtures::password_reset_token()
            .valid(id)
            .commit(db.clone())
            .await
            .expect("verified recovery proof");
        writer
            .recover_password(
                id,
                Some(CHANGED_HASH.into()),
                RECOVERED_HASH.into(),
                PasswordResetToken::hash_token(proof.token()),
            )
            .await
            .expect("verified recovery clears the latch");
        writer
            .record_password_mismatch(id, CHANGED_HASH)
            .await
            .expect("late verifier result cannot charge the replacement binding");
        let state = current().await.unwrap().unwrap();
        assert_eq!(state.password_failure_count, 0);
        assert!(!state.password_sign_in_disabled);
        assert_eq!(count(db.as_ref(), id).await, 0);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn disabled_password_cannot_issue_a_session_from_an_existing_registration_continuation() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let hash = "incomplete-account-password-proof";
        let user = DbFixtures::user()
            .password_hash(hash)
            .commit(db.clone())
            .await
            .expect("incomplete account");
        let id = user.id();
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        assert!(writer
            .can_continue_password_registration(id, hash)
            .await
            .unwrap());
        for _ in 0..10 {
            writer.record_password_mismatch(id, hash).await.unwrap();
        }
        assert!(!writer
            .can_continue_password_registration(id, hash)
            .await
            .unwrap());
        assert!(matches!(
            writer
                .complete_registration(
                    id,
                    Some(hash.into()),
                    "disabledpassword".into(),
                    Some(refresh(id)),
                    Some(0),
                )
                .await,
            Err(DomainError::InvalidToken)
        ));
        assert_eq!(count(db.as_ref(), id).await, 0);

        writer
            .complete_registration(id, Some(hash.into()), "sessionless".into(), None, Some(0))
            .await
            .expect("completion without password session remains available");
        assert_eq!(count(db.as_ref(), id).await, 0);
        assert!(writer.find_password_user(id).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
#[serial]
async fn concurrent_resets_and_old_credential_issue_have_one_reset_and_no_surviving_old_session() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let user = DbFixtures::user()
        .username("concurrentresetissuance")
        .password_hash("pre-reset-credential-hash")
        .commit(db.clone())
        .await
        .expect("user");
    let old = user.model().password_hash.clone();
    assert!(old.is_some(), "credential proof fixture required");
    let writer = Arc::new(SeaOrmAuthenticationSessionWriter::new(db.clone()));
    writer
        .issue(refresh(user.id()), old.clone())
        .await
        .expect("old session through real writer");
    let mut attempts = Vec::new();
    for replacement in ["reset-winner-one", "reset-winner-two"] {
        let proof = DbFixtures::password_reset_token()
            .valid(user.id())
            .commit(db.clone())
            .await
            .expect("distinct valid recovery proof");
        attempts.push((replacement, PasswordResetToken::hash_token(proof.token())));
    }
    let separate_pool = writer_barrier::independent_writer(db.as_ref()).await;
    let (held, holder) = writer_barrier::hold(&separate_pool, "users", user.id()).await;
    let barrier = Arc::new(tokio::sync::Barrier::new(3));
    let mut resets = Vec::new();
    for (replacement, proof_hash) in attempts {
        let writer = writer.clone();
        let barrier = barrier.clone();
        let old = old.clone();
        let id = user.id();
        resets.push(owned_task::spawn(async move {
            barrier.wait().await;
            (
                replacement,
                writer
                    .recover_password(id, old, replacement.into(), proof_hash)
                    .await,
            )
        }));
    }
    let issuer = {
        let writer = writer.clone();
        let barrier = barrier.clone();
        let old = old.clone();
        let id = user.id();
        owned_task::spawn(async move {
            barrier.wait().await;
            writer.issue(refresh(id), old).await
        })
    };
    writer_barrier::wait_for_blocked(db.as_ref(), holder, 3).await;
    held.commit()
        .await
        .expect("release lock before reset/issue linearization");
    let one = resets.remove(0).await.expect("first reset task");
    let two = resets.remove(0).await.expect("second reset task");
    let _old_issue_result = issuer.await.expect("old issuance task");
    // Either issuance linearizes before reset and is purged, or its stale proof
    // loses after reset. No interleaving may leave a stale refresh alive.
    assert_eq!(usize::from(one.1.is_ok()) + usize::from(two.1.is_ok()), 1);
    let loser = if one.1.is_ok() { &two.1 } else { &one.1 };
    assert!(matches!(
        loser,
        Err(iam_domain::error::DomainError::InvalidToken)
    ));
    assert_eq!(count(db.as_ref(), user.id()).await, 0);
    let winner = if one.1.is_ok() { one.0 } else { two.0 };
    let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT password_hash, auth_epoch, (SELECT COUNT(*) FROM password_reset_tokens WHERE user_id = $1) AS resets FROM users WHERE id = $1", [user.id().into()]))
        .await.expect("committed reset state").expect("user row");
    assert!(
        row.try_get::<String>("", "password_hash")
            .expect("password hash")
            == winner,
        "committed password must be exactly the reset winner"
    );
    assert_eq!(
        row.try_get::<i64>("", "resets").expect("reset token count"),
        0
    );
    assert_eq!(row.try_get::<String>("", "auth_epoch").expect("epoch"), "1");
    assert!(
        writer.issue(refresh(user.id()), old).await.is_err(),
        "stale verified password cannot issue after reset"
    );
    assert!(writer.issue(refresh(user.id()), Some(winner.into())).await.is_err(),
        "even a current credential snapshot cannot issue a stale epoch");
    let next = RefreshToken { auth_epoch: 1, ..refresh(user.id()) };
    writer
        .issue(next, Some(winner.into()))
        .await
        .expect("genuine post-reset issuance");
    assert_eq!(count(db.as_ref(), user.id()).await, 1);
    }).await;
}

#[tokio::test]
#[serial]
async fn reset_purge_failure_rolls_back_password_and_all_existing_sessions() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let user = DbFixtures::user()
        .username("resetpurgerollback")
        .password_hash("pre-reset-credential-hash")
        .commit(db.clone())
        .await
        .expect("user");
    let old = user.model().password_hash.clone();
    let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
    writer
        .issue(refresh(user.id()), old.clone())
        .await
        .expect("first session");
    writer
        .issue(refresh(user.id()), old.clone())
        .await
        .expect("second session");
    let proof = DbFixtures::password_reset_token()
        .valid(user.id())
        .commit(db.clone())
        .await
        .expect("valid recovery proof");
    let proof_hash = PasswordResetToken::hash_token(proof.token());
    let name = format!("test_purge_{}", Uuid::new_v4().simple());
    db.execute_raw(Statement::from_string(DatabaseBackend::Postgres, format!(
        "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.user_id = '{}' THEN RAISE EXCEPTION 'test session purge failure'; END IF; RETURN OLD; END $$", user.id())))
        .await.expect("fixture-owned SQL failure seam");
    let trigger = db.execute_raw(Statement::from_string(DatabaseBackend::Postgres, format!(
        "CREATE TRIGGER {name} BEFORE DELETE ON refresh_tokens FOR EACH ROW EXECUTE FUNCTION {name}()"))).await;
    if trigger.is_err() {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("DROP FUNCTION {name}()"),
        ))
        .await
        .expect("cleanup unused seam");
        panic!("unable to install fixture-owned purge failure seam");
    }
    let reset = writer
        .recover_password(user.id(), old.clone(), "must-not-persist".into(), proof_hash.clone())
        .await;
    // Remove test-owned objects before assertions, including the unexpected-success case.
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("DROP TRIGGER {name} ON refresh_tokens"),
    ))
    .await
    .expect("cleanup trigger");
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        format!("DROP FUNCTION {name}()"),
    ))
    .await
    .expect("cleanup function");
    assert!(reset.is_err());
    assert_eq!(count(db.as_ref(), user.id()).await, 2);
    // Successful issue with old proof confirms the credential update also rolled back.
    writer
        .issue(refresh(user.id()), old.clone())
        .await
        .expect("old credential and epoch remain current after rollback");
    assert_eq!(count(db.as_ref(), user.id()).await, 3);
    writer
        .recover_password(user.id(), old, "retry-wins".into(), proof_hash)
        .await
        .expect("the same recovery proof remains usable after rollback");
    assert_eq!(count(db.as_ref(), user.id()).await, 0);
    }).await;
}
