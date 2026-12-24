//! Database projection contract only: no subscriber, worker, mesh or credential cutover proof.
use crate::{common, fixture_cleanup, fixtures::DbFixtures};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait};
use std::collections::BTreeSet;
use uuid::Uuid;

const ISSUER: &str = "https://browser-admission.example.invalid";

fn public_jwk() -> String {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .unwrap_or_else(|_| panic!("projection fixture public key generation failed"));
    let point = key.public_key_raw();
    serde_json::json!({
        "kty": "EC", "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
    })
    .to_string()
}

async fn assert_columns(db: &impl ConnectionTrait) {
    let rows = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT column_name FROM information_schema.columns \
             WHERE table_schema='public' AND table_name='iam_browser_session_admission'",
        ))
        .await
        .unwrap_or_else(|_| panic!("projection column inspection failed"));
    let actual: BTreeSet<String> = rows
        .iter()
        .map(|row| {
            row.try_get("", "column_name")
                .unwrap_or_else(|_| panic!("projection column decoding failed"))
        })
        .collect();
    let expected: BTreeSet<String> = [
        "reference_hash",
        "issuer",
        "user_id",
        "auth_epoch",
        "public_jwk",
        "expires_at",
        "idle_expires_at",
        "terminated",
        "step_up_verified_at",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert!(
        actual == expected,
        "public.iam_browser_session_admission must expose exactly the nine admission fields"
    );
}

async fn assert_absent(db: &impl ConnectionTrait, reference: &str) {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM public.iam_browser_session_admission \
             WHERE reference_hash=$1",
            [reference.into()],
        ))
        .await
        .unwrap_or_else(|_| panic!("projection absence read failed"))
        .unwrap_or_else(|| panic!("projection absence count missing"));
    let count: i64 = row
        .try_get("", "count")
        .unwrap_or_else(|_| panic!("projection absence count decoding failed"));
    assert!(
        count == 0,
        "non-admissible reference must have no projected row"
    );
}

async fn assert_session(
    db: &impl ConnectionTrait,
    reference: &str,
    user: Uuid,
    key: &str,
    renewed: bool,
    terminated: bool,
) {
    let idle = if renewed {
        "2099-01-01 01:00:00+00"
    } else {
        "2099-01-01 00:30:00+00"
    };
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count, COUNT(*) FILTER (WHERE issuer=$2 AND user_id=$3 AND auth_epoch='0' \
          AND public_jwk::jsonb=$4::jsonb AND expires_at=TIMESTAMPTZ '2099-01-01 12:00:00+00' \
          AND idle_expires_at=$5::timestamptz AND terminated=$6) AS matching \
          FROM public.iam_browser_session_admission WHERE reference_hash=$1",
            [
                reference.into(),
                ISSUER.into(),
                user.into(),
                key.into(),
                idle.into(),
                terminated.into(),
            ],
        ))
        .await
        .unwrap_or_else(|_| panic!("projection lifecycle read failed"))
        .unwrap_or_else(|| panic!("projection lifecycle count missing"));
    let count: i64 = row
        .try_get("", "count")
        .unwrap_or_else(|_| panic!("projection lifecycle count decoding failed"));
    let matching: i64 = row
        .try_get("", "matching")
        .unwrap_or_else(|_| panic!("projection lifecycle match decoding failed"));
    assert!(
        count == 1 && matching == 1,
        "projection must contain exactly the expected session state"
    );
}

async fn insert_source(
    db: &impl ConnectionTrait,
    reference: &str,
    user: Uuid,
    key: &str,
    kind: &str,
) {
    let result = db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO public.iam_browser_states \
         (reference_hash,issuer,kind,public_jwk,user_id,auth_epoch,password_hash, \
          created_at,expires_at,idle_expires_at) \
         VALUES ($1,$2,$3,$4,$5,'0',CASE WHEN $3='pending' THEN 'synthetic-snapshot' ELSE NULL END, \
          TIMESTAMPTZ '2099-01-01 00:00:00+00', TIMESTAMPTZ '2099-01-01 12:00:00+00', \
          TIMESTAMPTZ '2099-01-01 00:30:00+00')",
        [reference.into(), ISSUER.into(), kind.into(), key.into(), user.into()],
    )).await.unwrap_or_else(|_| panic!("projection source insertion failed"));
    assert!(
        result.rows_affected() == 1,
        "source insertion must affect one fixture row"
    );
}

async fn mutate_source(db: &impl ConnectionTrait, reference: &str, sql: &str) {
    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            [reference.into()],
        ))
        .await
        .unwrap_or_else(|_| panic!("projection source lifecycle mutation failed"));
    assert!(
        result.rows_affected() == 1,
        "source mutation must affect one fixture row"
    );
}

async fn rollback_issuance(db: &DatabaseConnection, user: Uuid, key: &str) {
    let reference = "b".repeat(64);
    let tx = db
        .begin()
        .await
        .unwrap_or_else(|_| panic!("issuance transaction failed"));
    insert_source(&tx, &reference, user, key, "session").await;
    assert_session(&tx, &reference, user, key, false, false).await;
    assert_absent(db, &reference).await;
    tx.rollback()
        .await
        .unwrap_or_else(|_| panic!("issuance rollback failed"));
    assert_absent(db, &reference).await;
}

async fn lifecycle(db: &DatabaseConnection, user: Uuid, key: &str) {
    const RENEW: &str = "UPDATE public.iam_browser_states SET \
        idle_expires_at=TIMESTAMPTZ '2099-01-01 01:00:00+00' WHERE reference_hash=$1";
    const TERMINATE: &str =
        "UPDATE public.iam_browser_states SET terminated=TRUE WHERE reference_hash=$1";
    const DELETE: &str = "DELETE FROM public.iam_browser_states WHERE reference_hash=$1";
    let reference = "c".repeat(64);
    let tx = db
        .begin()
        .await
        .unwrap_or_else(|_| panic!("session transaction failed"));
    insert_source(&tx, &reference, user, key, "session").await;
    assert_session(&tx, &reference, user, key, false, false).await;
    assert_absent(db, &reference).await;
    tx.commit()
        .await
        .unwrap_or_else(|_| panic!("session commit failed"));
    assert_session(db, &reference, user, key, false, false).await;

    for (sql, was_renewed, was_terminated, renewed, terminated, deleted) in [
        (RENEW, false, false, true, false, false),
        (TERMINATE, true, false, true, true, false),
        (DELETE, true, true, true, true, true),
    ] {
        let tx = db
            .begin()
            .await
            .unwrap_or_else(|_| panic!("lifecycle rollback transaction failed"));
        mutate_source(&tx, &reference, sql).await;
        if deleted {
            assert_absent(&tx, &reference).await;
        } else {
            assert_session(&tx, &reference, user, key, renewed, terminated).await;
        }
        assert_session(db, &reference, user, key, was_renewed, was_terminated).await;
        tx.rollback()
            .await
            .unwrap_or_else(|_| panic!("lifecycle rollback failed"));
        assert_session(db, &reference, user, key, was_renewed, was_terminated).await;

        let tx = db
            .begin()
            .await
            .unwrap_or_else(|_| panic!("lifecycle commit transaction failed"));
        mutate_source(&tx, &reference, sql).await;
        if deleted {
            assert_absent(&tx, &reference).await;
        } else {
            assert_session(&tx, &reference, user, key, renewed, terminated).await;
        }
        assert_session(db, &reference, user, key, was_renewed, was_terminated).await;
        tx.commit()
            .await
            .unwrap_or_else(|_| panic!("lifecycle commit failed"));
        if deleted {
            assert_absent(db, &reference).await;
        } else {
            assert_session(db, &reference, user, key, renewed, terminated).await;
        }
    }
}

#[tokio::test]
#[serial_test::serial]
async fn browser_admission_projection_is_minimal_pending_free_and_transactional() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .unwrap_or_else(|_| panic!("fresh IAM PostgreSQL bootstrap failed"));
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        // Inspect before inserting anything: baseline must fail on the missing projection.
        assert_columns(db.as_ref()).await;
        let user = DbFixtures::create_user_with_email_password(
            &db,
            "admission-projection@example.invalid",
            "ProjectionFixture1a!",
            Some("admissionprojection"),
        )
        .await
        .unwrap_or_else(|_| panic!("projection synthetic account setup failed"));
        let key = public_jwk();
        let pending = "a".repeat(64);
        let tx = db
            .begin()
            .await
            .unwrap_or_else(|_| panic!("pending transaction failed"));
        insert_source(&tx, &pending, user.id(), &key, "pending").await;
        assert_absent(&tx, &pending).await;
        tx.commit()
            .await
            .unwrap_or_else(|_| panic!("pending commit failed"));
        assert_absent(db.as_ref(), &pending).await;
        rollback_issuance(db.as_ref(), user.id(), &key).await;
        lifecycle(db.as_ref(), user.id(), &key).await;
    })
    .await;
}
