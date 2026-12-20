//! The real STANDARD path, including PostgreSQL, two IAM roots and a TLS provider.
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;
#[path = "support/password_authority.rs"]
mod password_authority;

use anyhow::{ensure, Context as _};
use browser_session_client::{
    check_status, error, no_authenticated_cookie, no_store, BrowserSession,
};
use iam_configuration::SecurityMode;
use iam_infra::{auth::PasswordService, repository::entity::users};
use password_authority::Authority;
use reqwest::{Client, Method, StatusCode};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, Statement};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const EMAIL: &str = "authority@example.invalid";
const INPUT: &str = "Synthetic-account-123!";

async fn sign_in(
    client: &Client,
    base: &str,
    public: &str,
    password: &str,
    expected: StatusCode,
) -> anyhow::Result<()> {
    let mut browser = BrowserSession::at_listener(client.clone(), base, public)?;
    let response = browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": EMAIL, "password": password}))
        .send()
        .await?;
    check_status(&response, expected, "STANDARD sign-in")?;
    no_store(&response)?;
    if expected == StatusCode::OK {
        browser.remember_cookies(&response)?;
        ensure!(browser.has_session(), "missing final session");
    } else {
        no_authenticated_cookie(&response)?;
        let code = match expected {
            StatusCode::UNAUTHORIZED => "invalid_credentials",
            StatusCode::SERVICE_UNAVAILABLE => "authentication_unavailable",
            _ => anyhow::bail!("unexpected refusal category"),
        };
        error(response, expected, code).await?;
    }
    Ok(())
}

async fn check_state(
    db: &DatabaseConnection,
    id: Uuid,
    failures: i32,
    sessions: i64,
) -> anyhow::Result<String> {
    let user = users::Entity::find_by_id(id)
        .one(db)
        .await?
        .context("missing user")?;
    ensure!(
        user.auth_epoch == "0"
            && !user.password_sign_in_disabled
            && user.password_failure_count == failures,
        "credential state changed"
    );
    let observed: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS total FROM iam_browser_states WHERE user_id=$1 AND kind='session'",
            [id.into()],
        ))
        .await?
        .context("session count")?
        .try_get("", "total")?;
    ensure!(observed == sessions, "unexpected session count");
    user.password_hash.context("missing stored verifier")
}

async fn seed(db: &Arc<DatabaseConnection>, id: Uuid, binding: &str) -> anyhow::Result<()> {
    fixtures::DbFixtures::user()
        .id(id)
        .username("authorityuser")
        .password_hash(binding)
        .commit(db.clone())
        .await?;
    fixtures::DbFixtures::user_email()
        .user_id(id)
        .email(EMAIL)
        .with_primary(true)
        .with_verified(true)
        .commit(db.clone())
        .await?;
    Ok(())
}

struct Listener<'a> {
    client: &'a Client,
    base: &'a str,
    db: &'a DatabaseConnection,
    id: Uuid,
}

impl Listener<'_> {
    async fn exercise_original(
        &self,
        authority: &mut Authority,
        original: &PasswordService,
        binding: &str,
    ) -> anyhow::Result<()> {
        sign_in(
            self.client,
            self.base,
            self.base,
            "Synthetic-different-123!",
            StatusCode::UNAUTHORIZED,
        )
        .await?;
        ensure!(
            check_state(self.db, self.id, 1, 0).await? == binding,
            "mismatch rewrote binding"
        );
        authority.apply("refuse");
        sign_in(
            self.client,
            self.base,
            self.base,
            INPUT,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await?;
        ensure!(
            original.hash_password(self.id, INPUT).await.is_err(),
            "unprotected write"
        );
        ensure!(
            check_state(self.db, self.id, 1, 0).await? == binding,
            "outage changed binding"
        );
        authority.apply("allow");
        sign_in(self.client, self.base, self.base, INPUT, StatusCode::OK).await?;
        ensure!(
            check_state(self.db, self.id, 0, 1).await? == binding,
            "unexpected rewrap"
        );
        authority.apply("rotate");
        sign_in(
            self.client,
            self.base,
            self.base,
            INPUT,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await?;
        ensure!(
            check_state(self.db, self.id, 0, 1).await? == binding,
            "stale issuer wrote"
        );
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires the verified disposable OpenBao 2.6.2 executable and native IT lease"]
async fn standard_rotation_and_outage_preserve_writer_authority() -> anyhow::Result<()> {
    let mut authority = Authority::start();
    let profile = authority.profile(1);
    let original = PasswordService::configured(&profile, SecurityMode::Verified).await?;
    let id = Uuid::new_v4();
    let binding = original.hash_password(id, INPUT).await?;
    ensure!(
        binding.starts_with("$oodhive-v1$standard$argon2id-v19-m524288-t3-p4$")
            && !binding.contains(INPUT)
            && binding.len() <= 255,
        "unexpected verifier format"
    );
    ensure!(
        !original
            .verify_password(Uuid::new_v4(), INPUT, &binding)
            .await?,
        "account binding missing"
    );
    let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
        Arc::new(common::MockEventPublisher::new()),
        move |config| config.password_verifier = profile,
        std::convert::identity,
    ))
    .await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            seed(&db, id, &binding).await?;
            let first = Listener {
                client: &client,
                base: &base,
                db: &db,
                id,
            };
            first
                .exercise_original(&mut authority, &original, &binding)
                .await?;
            let second = authority.profile(2);
            let active = PasswordService::configured(&second, SecurityMode::Verified).await?;
            let (replica, other) = Box::pin(browser_tls::setup_browser_tls_replica(
                &fixture,
                &base,
                move |config| config.password_verifier = second,
            ))
            .await?;
            sign_in(&other, &replica, &base, INPUT, StatusCode::OK).await?;
            let upgraded = check_state(&db, id, 0, 2).await?;
            ensure!(
                upgraded != binding && upgraded.contains("$2$") && upgraded.contains(":v2:"),
                "rotation did not install the new version"
            );
            authority.apply("retire");
            ensure!(
                active.verify_password(id, INPUT, &binding).await.is_err(),
                "retired key used"
            );
            ensure!(
                original.hash_password(id, INPUT).await.is_err(),
                "profile rollback"
            );
            sign_in(&other, &replica, &base, INPUT, StatusCode::OK).await?;
            ensure!(
                check_state(&db, id, 0, 3).await? == upgraded,
                "unexpected second upgrade"
            );
            drop(authority);
            sign_in(
                &other,
                &replica,
                &base,
                INPUT,
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await?;
            ensure!(
                check_state(&db, id, 0, 3).await? == upgraded,
                "offline authority changed state"
            );
            Ok(())
        }),
    )
    .await
}
