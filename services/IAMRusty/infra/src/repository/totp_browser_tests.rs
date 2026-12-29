//! Pure regression cases for the original password factor attempt boundary.
use super::{credentials, step, SeaOrmTotpStore, TotpCipher, MAX_ATTEMPTS};
use crate::repository::entity::users;
use chrono::{Duration, Utc};
use iam_domain::port::totp::{TotpError, TotpStore};
use sea_orm::{DbBackend, MockDatabase};
use std::sync::Arc;
use uuid::Uuid;

fn user() -> users::Model {
    users::Model {
        id: Uuid::new_v4(),
        username: Some("factorfixture".into()),
        avatar_url: None,
        password_hash: Some("synthetic-hash".into()),
        auth_epoch: "3".into(),
        password_failure_count: 0,
        password_sign_in_disabled: false,
        lifecycle_status: "active".into(),
        suspended_at: None,
        deletion_requested_at: None,
        erasure_due_at: None,
        erased_at: None,
        created_at: Utc::now().naive_utc(),
        updated_at: Utc::now().naive_utc(),
    }
}

fn mounted_key() -> tempfile::NamedTempFile {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&[19_u8; 32]).unwrap();
    file
}

fn enrollment(user: &users::Model, cipher: &TotpCipher) -> credentials::Model {
    let id = Uuid::new_v4();
    let (_, sealed_seed) = cipher.provision(user.id, id).unwrap();
    credentials::Model {
        user_id: user.id,
        enrollment_id: id,
        sealed_seed,
        expires_at: Utc::now() + Duration::minutes(10),
        last_used_step: Some(step(Utc::now()) - 1),
        login_window_started_at: Some(Utc::now()),
        login_attempts: 0,
    }
}

#[tokio::test]
async fn browser_totp_preparation_uses_the_original_attempt_throttle() {
    let key = mounted_key();
    let cipher = TotpCipher::from_mounted_file(key.path()).unwrap();
    let user = user();
    let mut row = enrollment(&user, &cipher);
    row.login_attempts = MAX_ATTEMPTS;
    let db = Arc::new(
        MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row.clone()]])
            .append_query_results([vec![user.clone()]])
            .append_query_results([vec![row]])
            .into_connection(),
    );
    let store = SeaOrmTotpStore::new(db.clone(), Some(key.path())).unwrap();
    assert!(matches!(
        store
            .verify_login(user.id, "synthetic-hash", Some("000000"))
            .await,
        Err(TotpError::Throttled)
    ));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(!log.contains("UPDATE ") && !log.contains("INSERT INTO"));
    assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
}

#[tokio::test]
async fn browser_totp_wrong_code_retains_the_original_debit_without_consumption() {
    let key = mounted_key();
    let cipher = TotpCipher::from_mounted_file(key.path()).unwrap();
    let user = user();
    let row = enrollment(&user, &cipher);
    let mut debited = row.clone();
    debited.login_attempts = 1;
    let db = Arc::new(
        MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row.clone()]])
            .append_query_results([vec![user.clone()]])
            .append_query_results([vec![row]])
            .append_query_results([vec![debited]])
            .into_connection(),
    );
    let store = SeaOrmTotpStore::new(db.clone(), Some(key.path())).unwrap();
    assert!(matches!(
        store
            .verify_login(user.id, "synthetic-hash", Some("invalid"))
            .await,
        Err(TotpError::InvalidProof)
    ));
    drop(store);
    let log =
        format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log()).replace("\\\"", "\"");
    assert!(log.contains("login_attempts") && log.contains("COMMIT"));
    assert!(!log.contains("SET \"last_used_step\"") && !log.contains("INSERT INTO"));
}
