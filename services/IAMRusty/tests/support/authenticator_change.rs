//! Browser factor rotation with real writer state, no shared accounts.
use super::{
    accept_session, activate_with_backup, assert_account, begin, code, different_code, factor,
    password, pending_factor, setup, usable_step, EMAIL, PASSWORD,
};
use crate::{
    browser_session_client::{
        check_status, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    fixture_cleanup,
    fixtures::DbFixtures,
};
use anyhow::{ensure, Context as _};
use iam_domain::port::repository::AuthenticationSessionWriter as _;
use iam_infra::repository::SeaOrmAuthenticationSessionWriter;
use reqwest::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

async fn action(
    browser: &mut BrowserSession,
    path: &str,
    body: Value,
    status: StatusCode,
) -> anyhow::Result<Value> {
    let response = browser
        .signed(Method::POST, path)
        .await?
        .json(&body)
        .send()
        .await?;
    check_status(&response, status, "authenticator change")?;
    no_store(&response)?;
    no_authenticated_cookie(&response)?;
    safe_json(response).await
}

async fn state(db: &DatabaseConnection, owner: Uuid) -> anyhow::Result<(Uuid, i64, i64)> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT t.enrollment_id,
         (SELECT count(*) FROM iam_browser_session_admission s
          WHERE s.user_id=u.id AND s.auth_epoch=u.auth_epoch AND NOT s.terminated) AS sessions,
         (SELECT CASE WHEN count(*)=0 OR bool_and(e.payload_json->>'email'=$2
          AND NOT (e.payload_json ?| ARRAY['recovery_code','otpauth_uri','code','secret']))
          THEN count(*) ELSE -1 END FROM rustycog_outbox_events e
          WHERE e.aggregate_id=u.id AND e.event_type='authenticator_changed') AS messages
         FROM users u JOIN totp_credentials t ON t.user_id=u.id
         JOIN iam_totp_recovery r ON r.user_id=u.id AND r.enrollment_id=t.enrollment_id
         WHERE u.id=$1 AND t.last_used_step IS NOT NULL AND octet_length(r.digest)=32",
            [owner.into(), EMAIL.into()],
        ))
        .await?
        .context("missing active authenticator or recovery digest")?;
    Ok((
        row.try_get("", "enrollment_id")?,
        row.try_get("", "sessions")?,
        row.try_get("", "messages")?,
    ))
}

fn setup_values(body: &Value) -> anyhow::Result<(Uuid, [u8; 20])> {
    let id = body["enrollment_id"]
        .as_str()
        .context("missing setup id")?
        .parse()?;
    let seed = super::seed_from_uri(body["otpauth_uri"].as_str().context("missing setup URI")?)?;
    Ok((id, seed))
}

async fn pending_notice(
    db: &DatabaseConnection,
    owner: Uuid,
    expected: bool,
) -> anyhow::Result<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM iam_totp_notices WHERE user_id=$1) AS pending",
            [owner.into()],
        ))
        .await?
        .context("notice state")?;
    assert_eq!(row.try_get::<bool>("", "pending")?, expected);
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn active_factor_clears_and_suppresses_password_notices() -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = DbFixtures::create_user_with_email_password(
                &db,
                EMAIL,
                PASSWORD,
                Some("protectednotice"),
            )
            .await?;
            let id = owner.id();
            let account = super::password_session(&client, &base, id).await?;
            let (enrollment, seed) = begin(&gateway, &account).await?;
            let notice = || {
                db.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "INSERT INTO iam_totp_notices(user_id) VALUES ($1)",
                    [id.into()],
                ))
            };
            notice().await?;
            let step = usable_step(None).await?;
            activate_with_backup(&gateway, &account, enrollment, &code(&seed, step)).await?;
            pending_notice(&db, id, false).await?;

            // A pre-existing row must not prompt a protected user, independently
            // of the activation-time cleanup and the event producer's filter.
            notice().await?;
            let mut current = pending_factor(&client, &base, EMAIL).await?;
            let response =
                factor(&mut current, &code(&seed, usable_step(Some(step)).await?)).await?;
            check_status(&response, StatusCode::OK, "protected sign-in")?;
            ensure!(safe_json(response).await?.get("recommend_totp").is_none());
            pending_notice(&db, id, true).await?;
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM iam_totp_notices WHERE user_id=$1",
                [id.into()],
            ))
            .await?;
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE users SET password_failure_count=9 WHERE id=$1",
                [id.into()],
            ))
            .await?;
            let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
            writer
                .record_password_mismatch(
                    id,
                    owner
                        .model()
                        .password_hash
                        .as_deref()
                        .context("missing password fixture")?,
                )
                .await?;
            ensure!(
                writer.find_password_user(id).await?.is_none(),
                "threshold transition required"
            );
            pending_notice(&db, id, false).await
        }),
    )
    .await
}

async fn reject_old_app(
    pending: &mut BrowserSession,
    old: &[u8; 20],
    new: &[u8; 20],
    previous: u64,
) -> anyhow::Result<u64> {
    let mut step = usable_step(Some(previous)).await?;
    // Independent six-digit sequences can collide. Only compare distinct displays.
    if code(old, step) == code(new, step) {
        step = usable_step(Some(step)).await?;
    }
    ensure!(
        code(old, step) != code(new, step),
        "app displays must differ"
    );
    super::error(
        factor(pending, &code(old, step)).await?,
        StatusCode::BAD_REQUEST,
        "invalid_code",
    )
    .await?;
    Ok(step)
}

#[tokio::test]
#[serial_test::serial]
async fn replacement_keeps_only_the_newly_authenticated_session() -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = DbFixtures::create_user_with_email_password(
                &db,
                EMAIL,
                PASSWORD,
                Some("plannedapp"),
            )
            .await?
            .id();
            // A lower-sorting secondary is also verified; the primary must win.
            DbFixtures::user_email()
                .id(Uuid::from_u128(1))
                .user_id(owner)
                .email("other-verified@example.invalid")
                .with_primary(false)
                .with_verified(true)
                .commit(db.clone())
                .await?;
            let (mut original, login) = password(&client, &base, EMAIL, PASSWORD).await?;
            let account = accept_session(&mut original, login, &base, owner).await?;
            let (old_id, old_seed) = begin(&gateway, &account).await?;
            let activation = usable_step(None).await?;
            let backup =
                activate_with_backup(&gateway, &account, old_id, &code(&old_seed, activation))
                    .await?;
            let intent = action(
                &mut original,
                "authenticator",
                json!({"action":"request"}),
                StatusCode::CREATED,
            )
            .await?;
            let start = json!({"action":"begin","request_id":intent["request_id"]});
            action(
                &mut original,
                "authenticator",
                start.clone(),
                StatusCode::CONFLICT,
            )
            .await?;
            assert_eq!(state(&db, owner).await?, (old_id, 1, 0));

            let mut current = pending_factor(&client, &base, EMAIL).await?;
            let old_step = usable_step(Some(activation)).await?;
            let login = factor(&mut current, &code(&old_seed, old_step)).await?;
            accept_session(&mut current, login, &base, owner).await?;
            let setup = action(&mut current, "authenticator", start, StatusCode::CREATED).await?;
            let (new_id, seed) = setup_values(&setup)?;
            let step = usable_step(None).await?;
            let submit =
                |value: String| json!({"action":"confirm","enrollment_id":new_id,"code":value});
            action(
                &mut current,
                "authenticator",
                submit(different_code(&seed, step)),
                StatusCode::BAD_REQUEST,
            )
            .await?;
            assert_eq!(state(&db, owner).await?, (old_id, 2, 0));
            let changed = action(
                &mut current,
                "authenticator",
                submit(code(&seed, step)),
                StatusCode::OK,
            )
            .await?;
            ensure!(changed["recovery_code"]
                .as_str()
                .is_some_and(|s| s.len() == 43 && s != backup));
            assert_eq!(state(&db, owner).await?, (new_id, 1, 1));
            assert_account(&mut current, &base, owner).await?;
            let denied = original
                .request(Method::POST, "challenge")
                .json(&json!({"operation":"renew"}))
                .send()
                .await?;
            check_status(&denied, StatusCode::UNAUTHORIZED, "earlier renewal closed")?;
            let mut pending = pending_factor(&client, &base, EMAIL).await?;
            reject_old_app(&mut pending, &old_seed, &seed, step).await?;
            assert_eq!(state(&db, owner).await?, (new_id, 1, 1));
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn recovery_cancel_preserves_factor_then_success_consumes_code_without_sign_in(
) -> anyhow::Result<()> {
    let (fixture, base, client, gateway) = Box::pin(setup()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner =
                DbFixtures::create_user_with_email_password(&db, EMAIL, PASSWORD, Some("lostapp"))
                    .await?
                    .id();
            let account = super::password_session(&client, &base, owner).await?;
            let (id, seed) = begin(&gateway, &account).await?;
            let backup = activate_with_backup(
                &gateway,
                &account,
                id,
                &code(&seed, usable_step(None).await?),
            )
            .await?;
            let mut pending = pending_factor(&client, &base, EMAIL).await?;
            let start = json!({"action":"recover","recovery_code":backup});
            let setup = action(&mut pending, "mfa", start.clone(), StatusCode::CREATED).await?;
            let (cancelled, _) = setup_values(&setup)?;
            action(
                &mut pending,
                "mfa",
                json!({"action":"cancel","enrollment_id":cancelled}),
                StatusCode::OK,
            )
            .await?;
            assert_eq!(state(&db, owner).await?, (id, 1, 0));
            let next = action(&mut pending, "mfa", start.clone(), StatusCode::CREATED).await?;
            let (new_id, new_seed) = setup_values(&next)?;
            ensure!(new_id != cancelled);
            let step = usable_step(None).await?;
            let body =
                json!({"action":"confirm","enrollment_id":new_id,"code":code(&new_seed, step)});
            let result = action(&mut pending, "mfa", body, StatusCode::OK).await?;
            ensure!(result["recovery_code"]
                .as_str()
                .is_some_and(|s| s.len() == 43 && s != backup));
            assert_eq!(state(&db, owner).await?, (new_id, 0, 1));
            let mut again = pending_factor(&client, &base, EMAIL).await?;
            action(&mut again, "mfa", start, StatusCode::BAD_REQUEST).await?;
            assert_eq!(state(&db, owner).await?, (new_id, 0, 1));
            let fresh = reject_old_app(&mut again, &seed, &new_seed, step).await?;
            let login = factor(&mut again, &code(&new_seed, fresh)).await?;
            accept_session(&mut again, login, &base, owner).await?;
            assert_eq!(state(&db, owner).await?, (new_id, 1, 1));
            Ok(())
        }),
    )
    .await
}
