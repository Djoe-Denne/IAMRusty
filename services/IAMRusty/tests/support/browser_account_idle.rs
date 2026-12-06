//! Direct account reads execute the real command and fence without renewing idle.
use crate::{
    browser_session_client::{check_status, error, safe_json, BrowserSession},
    browser_tls, fixture_cleanup,
    fixtures::DbFixtures,
    PASSWORD,
};
use anyhow::{ensure, Context as _};
use reqwest::{Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

async fn idle_deadline(
    db: &DatabaseConnection,
    user: Uuid,
) -> anyhow::Result<chrono::DateTime<chrono::Utc>> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT idle_expires_at AS deadline FROM iam_browser_states \
             WHERE user_id=$1 AND kind='session'",
            [user.into()],
        ))
        .await?
        .context("established browser session missing")?;
    Ok(row.try_get("", "deadline")?)
}

async fn shorten_idle(db: &DatabaseConnection, user: Uuid) -> anyhow::Result<()> {
    let changed = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE iam_browser_states SET idle_expires_at=clock_timestamp()+interval '5 minutes' \
             WHERE user_id=$1 AND kind='session'",
            [user.into()],
        ))
        .await?;
    ensure!(changed.rows_affected() == 1, "expected exactly one session");
    Ok(())
}

async fn assert_reads_preserve_idle(
    browser: &mut BrowserSession,
    db: &DatabaseConnection,
    user: Uuid,
) -> anyhow::Result<chrono::DateTime<chrono::Utc>> {
    let before = idle_deadline(db, user).await?;
    for _ in 0..2 {
        let response = browser.signed(Method::GET, "account").await?.send().await?;
        check_status(&response, StatusCode::OK, "direct account command")?;
        let account = safe_json(response).await?;
        ensure!(account["id"] == user.to_string(), "real account required");
        ensure!(
            idle_deadline(db, user).await? == before,
            "account validation must never extend the idle deadline"
        );
    }
    Ok(before)
}

async fn assert_renewal_and_expiry(
    browser: &mut BrowserSession,
    db: &DatabaseConnection,
    user: Uuid,
    before: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<()> {
    let renewed = browser
        .signed(Method::POST, "renew")
        .await?
        .json(&serde_json::json!({}))
        .send()
        .await?;
    check_status(
        &renewed,
        StatusCode::NO_CONTENT,
        "explicit activity renewal",
    )?;
    ensure!(
        idle_deadline(db, user).await? > before,
        "explicit renewal must extend the idle deadline"
    );
    let expiring = browser.signed(Method::GET, "account").await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE iam_browser_states SET idle_expires_at=clock_timestamp()-interval '1 second' \
         WHERE user_id=$1 AND kind='session'",
        [user.into()],
    ))
    .await?;
    let refused = expiring.send().await?;
    error(refused, StatusCode::UNAUTHORIZED, "session_unavailable").await?;
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn direct_account_preserves_idle_but_explicit_renewal_extends_it() -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let email = "browser-idle@example.invalid";
            let owner = DbFixtures::create_user_with_email_password(
                &fixture.db(),
                email,
                PASSWORD,
                Some("idleowner"),
            )
            .await?;
            let mut browser = BrowserSession::new(client, &base)?;
            let login = browser
                .signed(Method::POST, "password")
                .await?
                .json(&serde_json::json!({"email": email, "password": PASSWORD}))
                .send()
                .await?;
            check_status(&login, StatusCode::OK, "idle fixture login")?;
            browser.remember_cookies(&login)?;
            shorten_idle(&fixture.db(), owner.id()).await?;
            let before =
                assert_reads_preserve_idle(&mut browser, &fixture.db(), owner.id()).await?;
            assert_renewal_and_expiry(&mut browser, &fixture.db(), owner.id(), before).await?;
            Ok(())
        }),
    )
    .await
}
