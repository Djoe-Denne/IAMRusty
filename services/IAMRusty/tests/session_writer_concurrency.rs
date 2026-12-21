//! Credential mutation at the actual PostgreSQL account lock.
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;
#[path = "support/owned_task.rs"]
mod owned_task;
mod utils;
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use fixtures::DbFixtures;
use iam_domain::{
    entity::password_reset_token::PasswordResetToken, error::DomainError,
    port::repository::AuthenticationSessionWriter,
};
use iam_infra::repository::{
    authentication_session::SeaOrmAuthenticationSessionWriter,
    entity::{password_reset_tokens, users},
};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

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
        assert!(writer.find_password_user(id).await.unwrap().is_none());
        assert!(!writer
            .upgrade_password_binding(id, 0, OLD_HASH, "rotated")
            .await
            .unwrap());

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
        assert!(writer.find_password_user(id).await.unwrap().is_some());
    })
    .await;
}

#[tokio::test]
#[serial]
async fn exactly_one_reprotection_wins_without_resetting_epoch_or_failure_count() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let id = DbFixtures::user()
            .username("concurrentrotation")
            .password_hash("original")
            .commit(db.clone())
            .await
            .unwrap()
            .id();
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        writer
            .record_password_mismatch(id, "original")
            .await
            .unwrap();
        assert!(!writer
            .upgrade_password_binding(id, 1, "original", "wrong-epoch")
            .await
            .unwrap());
        assert!(!writer
            .upgrade_password_binding(id, 0, "obsolete", "wrong-binding")
            .await
            .unwrap());
        let pool = Arc::new(writer_barrier::independent_writer(db.as_ref()).await);
        let (held, holder) = writer_barrier::hold(&pool, "users", id).await;
        let attempts = [(db.clone(), "first"), (pool.clone(), "second")].map(|(pool, next)| {
            owned_task::spawn(async move {
                SeaOrmAuthenticationSessionWriter::new(pool)
                    .upgrade_password_binding(id, 0, "original", next)
                    .await
            })
        });
        writer_barrier::wait_for_blocked(db.as_ref(), holder, 2).await;
        held.commit().await.unwrap();
        let mut winners = 0;
        for task in attempts {
            winners += usize::from(task.await.unwrap().unwrap());
        }
        assert_eq!(winners, 1);
        let row = users::Entity::find_by_id(id)
            .one(db.as_ref())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.auth_epoch, "0");
        assert_eq!(row.password_failure_count, 1);
        assert!(matches!(
            row.password_hash.as_deref(),
            Some("first" | "second")
        ));
        let winner = row.password_hash.unwrap();
        writer
            .change_password(id, Some(winner.clone()), "changed".into())
            .await
            .unwrap();
        assert!(!writer
            .upgrade_password_binding(id, 0, &winner, "late")
            .await
            .unwrap());
        let current = writer.find_password_user(id).await.unwrap().unwrap();
        let retained_change = current.password_hash.as_deref() == Some("changed");
        assert!(
            retained_change,
            "a late upgrade cannot undo a credential change"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn latched_registration_can_finish_without_enabling_password_sign_in() {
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
        DbFixtures::user_email()
            .primary_verified(id)
            .commit(db.clone())
            .await
            .expect("primary");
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
        writer
            .complete_registration(id, Some(hash.into()), "sessionless".into(), 0)
            .await
            .expect("bound draft completion remains available");
        let saved = users::Entity::find_by_id(id)
            .one(&*db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.username.as_deref(), Some("sessionless"));
        assert!(saved.password_sign_in_disabled);
        assert_eq!(saved.password_failure_count, 10);
        assert!(writer.find_password_user(id).await.unwrap().is_none());
    })
    .await;
}

fn launch_reset(
    db: Arc<sea_orm::DatabaseConnection>,
    subject: Uuid,
    hash: String,
    replacement: &'static str,
) -> owned_task::OwnedTask<Result<(), DomainError>> {
    owned_task::spawn(async move {
        SeaOrmAuthenticationSessionWriter::new(db)
            .recover_password(
                subject,
                Some("pre-reset-credential-hash".into()),
                replacement.into(),
                hash,
            )
            .await
    })
}

#[tokio::test]
#[serial]
async fn concurrent_valid_recovery_proofs_have_one_winner_and_one_epoch_advance() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let user = DbFixtures::user()
            .username("concurrentrecovery")
            .password_hash("pre-reset-credential-hash")
            .commit(db.clone())
            .await
            .expect("user");
        let subject = user.id();
        let first = DbFixtures::password_reset_token()
            .valid(subject)
            .commit(db.clone())
            .await
            .unwrap();
        let second = DbFixtures::password_reset_token()
            .valid(subject)
            .commit(db.clone())
            .await
            .unwrap();
        assert_ne!(first.id(), second.id());
        let first_hash = PasswordResetToken::hash_token(first.token());
        let second_hash = PasswordResetToken::hash_token(second.token());
        assert!(first_hash != second_hash, "fixture proofs must be distinct");

        let separate = Arc::new(writer_barrier::independent_writer(db.as_ref()).await);
        let (held, holder) = writer_barrier::hold(&separate, "users", subject).await;
        let first = launch_reset(db.clone(), subject, first_hash, "reset-winner-one");
        let second = launch_reset(separate.clone(), subject, second_hash, "reset-winner-two");
        writer_barrier::wait_for_blocked(db.as_ref(), holder, 2).await;
        held.commit().await.expect("release recovery barrier");
        let winner = match (first.await.unwrap(), second.await.unwrap()) {
            (Ok(()), Err(DomainError::InvalidToken)) => "reset-winner-one",
            (Err(DomainError::InvalidToken), Ok(())) => "reset-winner-two",
            _ => panic!("exactly one verified recovery must win"),
        };
        let row = users::Entity::find_by_id(subject)
            .one(&*db)
            .await
            .unwrap()
            .unwrap();
        assert!(
            row.password_hash
                .as_deref()
                .is_some_and(|hash| hash == winner),
            "the stored password hash must come from the winning transaction"
        );
        assert_eq!(row.auth_epoch, "1");
        assert_eq!(
            password_reset_tokens::Entity::find()
                .filter(password_reset_tokens::Column::UserId.eq(subject))
                .count(&*db)
                .await
                .unwrap(),
            0
        );
    })
    .await;
}
