//! Mock writer-fence unit cases, not real PostgreSQL concurrency qualification.
use super::{valid_reference, PostgresBrowserSessionStore};
use crate::repository::{
    entity::{totp_credentials, user_emails, users},
    totp::SeaOrmTotpStore,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, Utc};
use iam_domain::{
    port::{
        browser_session::{
            BrowserGrant, BrowserLoginBootstrap, BrowserOperation, BrowserPasswordOutcome,
            BrowserSessionError, BrowserSessionStore,
        },
        totp::VerifiedTotpStep,
    },
    service::password_authentication::PreparedPasswordAuthentication,
};
use sea_orm::{DatabaseConnection, DbBackend, DbErr, MockDatabase, MockExecResult, Value};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

fn account() -> users::Model {
    let now = Utc::now().naive_utc();
    users::Model {
        id: Uuid::new_v4(),
        username: Some("browserfixture".into()),
        avatar_url: None,
        password_hash: Some("synthetic-password-snapshot".into()),
        auth_epoch: "3".into(),
        password_failure_count: 2,
        password_sign_in_disabled: false,
        lifecycle_status: "active".into(),
        suspended_at: None,
        deletion_requested_at: None,
        erasure_due_at: None,
        erased_at: None,
        created_at: now,
        updated_at: now,
    }
}

fn snapshot(user: &users::Model) -> PreparedPasswordAuthentication {
    PreparedPasswordAuthentication {
        user_id: user.id,
        auth_epoch: 3,
        verified_email_id: Uuid::new_v4(),
        password_hash: "synthetic-password-snapshot".into(),
    }
}

fn pending() -> BTreeMap<String, Value> {
    let now = Utc::now();
    BTreeMap::from([
        ("reference_hash".into(), "f".repeat(64).into()),
        ("issuer".into(), "https://iam.example.invalid".into()),
        ("kind".into(), "pending".into()),
        ("public_jwk".into(), "{}".into()),
        ("user_id".into(), Option::<Uuid>::None.into()),
        ("auth_epoch".into(), Option::<String>::None.into()),
        ("expires_at".into(), (now + Duration::minutes(10)).into()),
        (
            "idle_expires_at".into(),
            (now + Duration::minutes(10)).into(),
        ),
        ("terminated".into(), false.into()),
        ("guided_existing".into(), false.into()),
        ("work_bound".into(), false.into()),
        ("login_generation".into(), Option::<String>::None.into()),
    ])
}

fn grant() -> BrowserGrant {
    BrowserGrant {
        reference_hash: "f".repeat(64),
        operation: BrowserOperation::Password,
        user_id: None,
    }
}

fn exec() -> MockExecResult {
    MockExecResult {
        last_insert_id: 0,
        rows_affected: 1,
    }
}

fn store(db: Arc<DatabaseConnection>) -> PostgresBrowserSessionStore {
    let totp = Arc::new(SeaOrmTotpStore::new(db.clone(), None).expect("no key file"));
    PostgresBrowserSessionStore::new(
        db,
        "https://iam.example.invalid".into(),
        "https://iam.example.invalid".into(),
        totp,
    )
}

#[tokio::test]
async fn browser_session_stale_password_epoch_rolls_back_without_issuance() {
    let user = account();
    let mut snapshot = snapshot(&user);
    snapshot.auth_epoch = 2;
    let db = Arc::new(
        MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([exec()])
            .append_query_results([vec![user]])
            .append_query_results([vec![pending()]])
            .into_connection(),
    );
    let store = store(db.clone());
    assert!(matches!(
        store.finish_password(&grant(), &snapshot, "/").await,
        Err(BrowserSessionError::InvalidCredentials)
    ));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(log.contains("FOR UPDATE") && log.contains("ROLLBACK"));
    assert!(!log.contains("INSERT INTO") && !log.contains("COMMIT"));
}

fn verified_email(snapshot: &PreparedPasswordAuthentication) -> user_emails::Model {
    user_emails::Model {
        id: snapshot.verified_email_id,
        user_id: snapshot.user_id,
        email: "browser@example.invalid".into(),
        is_primary: true,
        is_verified: true,
        created_at: Utc::now().naive_utc(),
        updated_at: Utc::now().naive_utc(),
    }
}

#[tokio::test]
async fn browser_session_enabled_factor_persists_pending_but_never_an_authenticated_row() {
    let user = account();
    let snapshot = snapshot(&user);
    let factor = totp_credentials::Model {
        user_id: user.id,
        enrollment_id: Uuid::new_v4(),
        sealed_seed: b"synthetic-sealed-seed".to_vec(),
        expires_at: Utc::now() + Duration::minutes(10),
        last_used_step: Some(12),
        login_window_started_at: None,
        login_attempts: 0,
    };
    let db = Arc::new(
        MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([exec(), exec()])
            .append_query_results([vec![user]])
            .append_query_results([vec![pending()]])
            .append_query_results([vec![verified_email(&snapshot)]])
            .append_query_results([vec![factor]])
            .into_connection(),
    );
    let store = store(db.clone());
    assert!(matches!(
        store.finish_password(&grant(), &snapshot, "/status").await,
        Ok(BrowserPasswordOutcome::PendingFactor)
    ));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(log.contains("kind='factor'") && log.contains("COMMIT"));
    assert!(!log.contains("INSERT INTO") && !log.contains("refresh_tokens"));
}

#[tokio::test]
async fn browser_session_factor_off_commits_browser_row_without_legacy_credentials() {
    let user = account();
    let snapshot = snapshot(&user);
    let db = Arc::new(
        MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([exec(), exec(), exec(), exec()])
            .append_query_results([vec![user]])
            .append_query_results([vec![pending()]])
            .append_query_results([vec![verified_email(&snapshot)]])
            .append_query_results([Vec::<totp_credentials::Model>::new()])
            .into_connection(),
    );
    let store = store(db.clone());
    let outcome = store.finish_password(&grant(), &snapshot, "/status").await;
    assert!(matches!(outcome,
        Ok(BrowserPasswordOutcome::Authenticated { ref reference, user_id, .. })
        if valid_reference(reference) && user_id == snapshot.user_id));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(log.contains("'session'") && log.contains("kind='consumed'") && log.contains("COMMIT"));
    assert!(!log.contains("refresh_tokens") && !log.contains("access_token"));
}

fn public_key() -> String {
    let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let point = pair.public_key_raw();
    serde_json::json!({
        "kty": "EC", "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
    })
    .to_string()
}

#[tokio::test]
async fn mixed_login_claim_is_atomic_for_password_github_enterprise_and_mfa() {
    for (kind, enterprise, factor) in [
        ("pending", false, false),
        ("factor", false, true),
        ("provider_ready", false, false),
        ("provider_factor", false, true),
        ("provider_ready", true, false),
        ("provider_factor", true, true),
    ] {
        for won in [false, true] {
            let mut work = pending();
            work.insert("work_bound".into(), enterprise.into());
            work.insert("login_generation".into(), "d".repeat(64).into());
            let enrollment = factor.then(Uuid::new_v4);
            work.insert("kind".into(), kind.into());
            let mut claim = exec();
            claim.rows_affected = u64::from(won);
            let db = Arc::new(
                MockDatabase::new(DbBackend::Postgres)
                    .append_exec_results([exec(), claim, exec(), exec()])
                    .append_query_results([vec![work]])
                    .into_connection(),
            );
            let store = store(db.clone());
            let tx = store.transaction().await.unwrap();
            let row = store.state(&tx, &"f".repeat(64), true).await.unwrap();
            let outcome = store
                .insert_session_with_factor(&tx, &row, Uuid::new_v4(), 1, "/", enrollment)
                .await;
            if won {
                assert!(outcome.is_ok());
                tx.commit().await.unwrap();
            } else {
                assert!(matches!(outcome, Err(BrowserSessionError::FlowUnavailable)));
                tx.rollback().await.unwrap();
            }
            drop(store);
            let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
            let fence = log
                .find("UPDATE iam_browser_login_generations SET claimed=TRUE")
                .unwrap();
            assert!(log.contains("AND NOT claimed"));
            assert!(log.contains("expires_at>clock_timestamp()"));
            if won {
                let session = log.find("INSERT INTO iam_browser_states").unwrap();
                assert!(fence < session && session < log.find("COMMIT").unwrap());
            } else {
                assert!(
                    log.contains("ROLLBACK") && !log.contains("INSERT INTO iam_browser_states")
                );
                assert!(!log.contains("kind='consumed'"));
            }
        }
    }
}

#[tokio::test]
async fn enterprise_keys_never_replace_a_pending_tab_or_reopen_a_closed_generation() {
    let generation = URL_SAFE_NO_PAD.encode([7_u8; 32]);
    let key = public_key();
    for (open, duplicate) in [(true, false), (true, true), (false, false)] {
        let count = BTreeMap::<String, Value>::from([("count".into(), 1_i64.into())]);
        let mut state = pending();
        state.insert("public_jwk".into(), key.clone().into());
        let mut bound = exec();
        bound.rows_affected = u64::from(!duplicate);
        let current = BTreeMap::<String, Value>::from([
            ("generation_hash".into(), super::hash(&generation).into()),
            ("guided_existing".into(), true.into()),
            (
                "expires_at".into(),
                (Utc::now() + Duration::minutes(5)).into(),
            ),
            ("claimed".into(), (!open).into()),
        ]);
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_results([
                    exec(),
                    exec(),
                    exec(),
                    exec(),
                    exec(),
                    exec(),
                    bound,
                    exec(),
                ])
                .append_query_results([
                    vec![count.clone()],
                    vec![count.clone()],
                    vec![state],
                    vec![current],
                    vec![count],
                ])
                .into_connection(),
        );
        let store = store(db.clone());
        let outcome = store
            .challenge_login(BrowserLoginBootstrap {
                operation: BrowserOperation::EnterpriseStart,
                public_jwk: &key,
                generation: Some(&generation),
                pending: None,
                session: None,
                guided_existing: false,
            })
            .await;
        if open && !duplicate {
            let challenge = outcome.unwrap();
            assert!(challenge.new_generation.is_none());
            assert_ne!(challenge.flow_reference.unwrap(), generation);
        } else {
            assert!(matches!(outcome, Err(BrowserSessionError::FlowUnavailable)));
        }
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("RETURNING generation_hash,expires_at,guided_existing,claimed"));
        assert!(!log.contains("terminated=TRUE") && !log.contains("kind='consumed'"));
        assert_eq!(
            log.contains("INSERT INTO iam_browser_challenges"),
            open && !duplicate
        );
        assert_eq!(log.contains("ROLLBACK"), !open || duplicate);
    }
}

#[tokio::test]
async fn expired_generation_rotates_without_reviving_the_old_cookie() {
    let expired_cookie = URL_SAFE_NO_PAD.encode([9_u8; 32]);
    for operation in [
        BrowserOperation::Password,
        BrowserOperation::GithubStart,
        BrowserOperation::EnterpriseStart,
    ] {
        let key = public_key();
        let count = BTreeMap::<String, Value>::from([("count".into(), 1_i64.into())]);
        let mut state = pending();
        state.insert("public_jwk".into(), key.clone().into());
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_results((0..9).map(|_| exec()))
                .append_query_results([
                    vec![count.clone()],
                    vec![count.clone()],
                    vec![state],
                    Vec::new(),
                    vec![count],
                ])
                .into_connection(),
        );
        let store = store(db.clone());
        let challenge = store
            .challenge_login(BrowserLoginBootstrap {
                operation,
                public_jwk: &key,
                generation: Some(&expired_cookie),
                pending: None,
                session: None,
                guided_existing: false,
            })
            .await
            .unwrap();
        let fresh = challenge.new_generation.unwrap();
        assert!(valid_reference(&fresh) && fresh != expired_cookie);
        assert_ne!(challenge.flow_reference.unwrap(), fresh);
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("expires_at>clock_timestamp()"));
        assert!(log.contains("INSERT INTO iam_browser_login_generations"));
        assert!(log.contains(&super::hash(&fresh)) && !log.contains(&fresh));
        assert!(log.contains("expires_at=LEAST(expires_at,$6)"));
    }
}

#[tokio::test]
async fn ordinary_login_loser_stops_before_password_or_provider_issuance() {
    for operation in [BrowserOperation::Password, BrowserOperation::Complete] {
        let mut state = pending();
        if operation == BrowserOperation::Complete {
            state.insert("kind".into(), "provider_ready".into());
        }
        state.insert("login_generation".into(), "e".repeat(64).into());
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_results([exec()])
                .append_query_results([vec![state], Vec::new()])
                .into_connection(),
        );
        let store = store(db.clone());
        let tx = store.transaction().await.unwrap();
        let result = store.locked_state(&tx, &"f".repeat(64), operation).await;
        assert!(matches!(result, Err(BrowserSessionError::FlowUnavailable)));
        tx.rollback().await.unwrap();
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("FROM iam_browser_login_generations"));
        assert!(log.contains("AND NOT claimed") && log.contains("expires_at>clock_timestamp()"));
        assert!(!log.contains("INSERT INTO") && !log.contains("UPDATE iam_browser_states"));
    }
}

#[tokio::test]
async fn browser_session_same_key_retry_never_revives_or_extends_the_flow() {
    let key = public_key();
    for kind in ["pending", "factor", "consumed"] {
        let mut row = pending();
        row.insert("public_jwk".into(), key.clone().into());
        row.insert("kind".into(), kind.into());
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_exec_results([exec()])
                .append_query_results([vec![row]])
                .into_connection(),
        );
        let store = store(db.clone());
        let tx = store.transaction().await.unwrap();
        let reference = URL_SAFE_NO_PAD.encode([7_u8; 32]);
        let result = store
            .start_flow(
                &tx,
                Some(&reference),
                Some(&key),
                BrowserOperation::Password,
            )
            .await;
        if kind == "pending" {
            assert!(matches!(result, Ok((_, None))));
        } else {
            assert!(matches!(result, Err(BrowserSessionError::FlowUnavailable)));
        }
        drop(tx);
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(!log.contains("INSERT INTO") && !log.contains("UPDATE iam_browser_states"));
        assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
    }
}

fn factor_state(snapshot: &PreparedPasswordAuthentication) -> BTreeMap<String, Value> {
    let mut row = pending();
    row.insert("kind".into(), "factor".into());
    row.insert("user_id".into(), snapshot.user_id.into());
    row.insert("auth_epoch".into(), snapshot.auth_epoch.to_string().into());
    row
}

fn factor_pending(snapshot: &PreparedPasswordAuthentication) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("user_id".into(), snapshot.user_id.into()),
        ("auth_epoch".into(), snapshot.auth_epoch.to_string().into()),
        (
            "password_hash".into(),
            snapshot.password_hash.clone().into(),
        ),
        (
            "verified_email_id".into(),
            snapshot.verified_email_id.into(),
        ),
        ("return_to".into(), "/status".into()),
    ])
}

fn factor_grant(snapshot: &PreparedPasswordAuthentication) -> BrowserGrant {
    BrowserGrant {
        reference_hash: "f".repeat(64),
        operation: BrowserOperation::Mfa,
        user_id: Some(snapshot.user_id),
    }
}

fn credential(user_id: Uuid, used: i64) -> totp_credentials::Model {
    totp_credentials::Model {
        user_id,
        enrollment_id: Uuid::new_v4(),
        sealed_seed: vec![],
        expires_at: Utc::now() + Duration::minutes(10),
        last_used_step: Some(used),
        login_window_started_at: None,
        login_attempts: 0,
    }
}

fn factor_db(
    user: &users::Model,
    snapshot: &PreparedPasswordAuthentication,
    credential: &totp_credentials::Model,
) -> MockDatabase {
    factor_base_db(user, snapshot)
        .append_query_results([vec![verified_email(snapshot)]])
        .append_query_results([vec![credential.clone()]])
}

fn factor_base_db(user: &users::Model, snapshot: &PreparedPasswordAuthentication) -> MockDatabase {
    MockDatabase::new(DbBackend::Postgres)
        .append_query_results([vec![factor_state(snapshot)]])
        .append_query_results([vec![user.clone()]])
        .append_query_results([vec![factor_state(snapshot)]])
        .append_query_results([vec![factor_pending(snapshot)]])
}

#[tokio::test]
async fn browser_session_mfa_consumes_the_step_and_session_in_one_commit() {
    let user = account();
    let snapshot = snapshot(&user);
    let step = Utc::now().timestamp().div_euclid(30);
    let credential = credential(user.id, step - 1);
    let mut consumed = credential.clone();
    consumed.last_used_step = Some(step);
    let db = Arc::new(
        factor_db(&user, &snapshot, &credential)
            .append_query_results([vec![consumed]])
            .append_exec_results([exec(), exec(), exec(), exec()])
            .into_connection(),
    );
    let store = store(db.clone());
    let proof = VerifiedTotpStep {
        enrollment_id: credential.enrollment_id,
        step,
    };
    let result = store
        .finish_mfa(&factor_grant(&snapshot), &snapshot, proof)
        .await;
    assert!(
        matches!(result, Ok(BrowserPasswordOutcome::Authenticated { ref reference, ref return_to, .. })
        if valid_reference(reference) && return_to == "/status")
    );
    drop(store);
    let log =
        format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log()).replace("\\\"", "\"");
    let consumed = log.find("UPDATE \"totp_credentials\"").unwrap();
    let issued = log.find("INSERT INTO iam_browser_states").unwrap();
    assert!(consumed < issued && log.contains("COMMIT"));
    assert!(log.contains("kind='consumed'") && !log.contains("refresh_tokens"));
}

#[tokio::test]
async fn browser_session_mfa_storage_failure_rolls_back_step_and_issuance() {
    let user = account();
    let snapshot = snapshot(&user);
    let step = Utc::now().timestamp().div_euclid(30);
    let credential = credential(user.id, step - 1);
    let mut consumed = credential.clone();
    consumed.last_used_step = Some(step);
    let db = Arc::new(
        factor_db(&user, &snapshot, &credential)
            .append_query_results([vec![consumed]])
            .append_exec_results([exec()])
            .append_exec_errors([DbErr::Custom("synthetic writer failure".into())])
            .into_connection(),
    );
    let store = store(db.clone());
    let proof = VerifiedTotpStep {
        enrollment_id: credential.enrollment_id,
        step,
    };
    assert!(matches!(
        store
            .finish_mfa(&factor_grant(&snapshot), &snapshot, proof)
            .await,
        Err(BrowserSessionError::Unavailable)
    ));
    drop(store);
    let log =
        format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log()).replace("\\\"", "\"");
    assert!(log.contains("UPDATE \"totp_credentials\"") && log.contains("ROLLBACK"));
    assert!(!log.contains("COMMIT") && !log.contains("refresh_tokens"));
}

#[tokio::test]
async fn browser_session_mfa_replayed_wrong_enrollment_or_expired_steps_cannot_issue() {
    for mode in ["replay", "enrollment", "expired"] {
        let user = account();
        let snapshot = snapshot(&user);
        let step = Utc::now().timestamp().div_euclid(30);
        let credential = credential(user.id, if mode == "replay" { step } else { step - 3 });
        let proof = VerifiedTotpStep {
            enrollment_id: if mode == "enrollment" {
                Uuid::new_v4()
            } else {
                credential.enrollment_id
            },
            step: if mode == "expired" { step - 2 } else { step },
        };
        let db = Arc::new(
            factor_db(&user, &snapshot, &credential)
                .append_exec_results([exec()])
                .into_connection(),
        );
        let store = store(db.clone());
        assert!(matches!(
            store
                .finish_mfa(&factor_grant(&snapshot), &snapshot, proof)
                .await,
            Err(BrowserSessionError::InvalidCode)
        ));
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log())
            .replace("\\\"", "\"");
        assert!(!log.contains("UPDATE \"totp_credentials\"") && !log.contains("INSERT INTO"));
        assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
    }
}

#[tokio::test]
async fn browser_session_mfa_rechecks_password_and_epoch_before_step_consumption() {
    for mode in ["password", "epoch"] {
        let mut user = account();
        let snapshot = snapshot(&user);
        if mode == "password" {
            user.password_hash = Some("changed-synthetic-hash".into());
        } else {
            user.auth_epoch = "4".into();
        }
        let step = Utc::now().timestamp().div_euclid(30);
        let credential = credential(user.id, step - 1);
        let db = Arc::new(
            factor_db(&user, &snapshot, &credential)
                .append_exec_results([exec()])
                .into_connection(),
        );
        let store = store(db.clone());
        let proof = VerifiedTotpStep {
            enrollment_id: credential.enrollment_id,
            step,
        };
        assert!(matches!(
            store
                .finish_mfa(&factor_grant(&snapshot), &snapshot, proof)
                .await,
            Err(BrowserSessionError::FlowUnavailable)
        ));
        drop(store);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(!log.contains("UPDATE ") && !log.contains("INSERT INTO"));
        assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
    }
}

#[tokio::test]
async fn browser_session_mfa_rechecks_verified_address_before_step_consumption() {
    let user = account();
    let snapshot = snapshot(&user);
    let mut address = verified_email(&snapshot);
    address.is_verified = false;
    let db = Arc::new(
        factor_base_db(&user, &snapshot)
            .append_query_results([vec![address]])
            .append_exec_results([exec()])
            .into_connection(),
    );
    let store = store(db.clone());
    let proof = VerifiedTotpStep {
        enrollment_id: Uuid::new_v4(),
        step: Utc::now().timestamp().div_euclid(30),
    };
    assert!(matches!(
        store
            .finish_mfa(&factor_grant(&snapshot), &snapshot, proof)
            .await,
        Err(BrowserSessionError::FlowUnavailable)
    ));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(!log.contains("UPDATE ") && !log.contains("INSERT INTO"));
    assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
}

fn session_state(user: &users::Model) -> BTreeMap<String, Value> {
    let mut row = pending();
    row.insert("kind".into(), "session".into());
    row.insert("user_id".into(), user.id.into());
    row.insert("auth_epoch".into(), user.auth_epoch.clone().into());
    row.insert(
        "expires_at".into(),
        (Utc::now() + Duration::hours(12)).into(),
    );
    row.insert(
        "idle_expires_at".into(),
        (Utc::now() + Duration::minutes(30)).into(),
    );
    row
}

fn session_db(user: &users::Model, row: BTreeMap<String, Value>) -> MockDatabase {
    MockDatabase::new(DbBackend::Postgres)
        .append_query_results([vec![row.clone()]])
        .append_query_results([vec![user.clone()]])
        .append_query_results([vec![row]])
}

#[tokio::test]
async fn browser_session_renewal_caps_idle_and_preserves_absolute_key_and_epoch() {
    let user = account();
    let db = Arc::new(
        session_db(&user, session_state(&user))
            .append_exec_results([exec(), exec()])
            .into_connection(),
    );
    let store = store(db.clone());
    let grant = BrowserGrant {
        reference_hash: "f".repeat(64),
        operation: BrowserOperation::Renew,
        user_id: Some(user.id),
    };
    assert!(store.renew(&grant).await.is_ok());
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(
        log.contains("LEAST(expires_at")
            && log.contains("idle_expires_at>$3")
            && log.contains("COMMIT")
    );
    assert!(
        !log.contains("SET expires_at")
            && !log.contains("SET public_jwk")
            && !log.contains("SET auth_epoch")
    );
}

#[tokio::test]
async fn browser_session_logout_commits_termination_before_success() {
    let user = account();
    let db = Arc::new(
        session_db(&user, session_state(&user))
            .append_exec_results([exec(), exec()])
            .into_connection(),
    );
    let store = store(db.clone());
    let grant = BrowserGrant {
        reference_hash: "f".repeat(64),
        operation: BrowserOperation::Logout,
        user_id: Some(user.id),
    };
    assert!(store.logout(&grant).await.is_ok());
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(log.find("SET terminated=TRUE").unwrap() < log.find("COMMIT").unwrap());
    assert!(!log.contains("SET idle_expires_at"));
}

#[tokio::test]
async fn browser_session_failed_logout_returns_unavailable_without_a_commit() {
    let user = account();
    let db = Arc::new(
        session_db(&user, session_state(&user))
            .append_exec_results([exec()])
            .append_exec_errors([DbErr::Custom("synthetic termination failure".into())])
            .into_connection(),
    );
    let store = store(db.clone());
    let grant = BrowserGrant {
        reference_hash: "f".repeat(64),
        operation: BrowserOperation::Logout,
        user_id: Some(user.id),
    };
    assert!(matches!(
        store.logout(&grant).await,
        Err(BrowserSessionError::Unavailable)
    ));
    drop(store);
    let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
    assert!(log.contains("ROLLBACK") && !log.contains("COMMIT"));
}

#[tokio::test]
async fn browser_session_prepared_reads_and_renewals_cannot_restore_logged_out_or_expired_state() {
    for operation in [BrowserOperation::Account, BrowserOperation::Renew] {
        for mode in ["terminated", "idle", "absolute", "epoch"] {
            let user = account();
            let mut row = session_state(&user);
            match mode {
                "terminated" => {
                    row.insert("terminated".into(), true.into());
                }
                "idle" => {
                    row.insert("idle_expires_at".into(), Utc::now().into());
                }
                "absolute" => {
                    row.insert("expires_at".into(), Utc::now().into());
                }
                _ => {
                    row.insert("auth_epoch".into(), "2".into());
                }
            }
            let db = Arc::new(
                session_db(&user, row)
                    .append_exec_results([exec()])
                    .into_connection(),
            );
            let store = store(db.clone());
            let grant = BrowserGrant {
                reference_hash: "f".repeat(64),
                operation,
                user_id: Some(user.id),
            };
            let result = if operation == BrowserOperation::Account {
                store.admit_account(&grant).await
            } else {
                store.renew(&grant).await
            };
            assert!(matches!(
                result,
                Err(BrowserSessionError::SessionUnavailable)
            ));
            drop(store);
            let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
            assert!(!log.contains("UPDATE ") && !log.contains("COMMIT"));
            assert!(log.contains("ROLLBACK"));
        }
    }
}
