//! STORY-012: profile reads and partial updates at the browser and IAM boundaries.

#[path = "support/browser_gateway.rs"]
mod browser_gateway;
#[path = "support/browser_session_client.rs"]
mod browser_session_client;
#[path = "support/browser_tls.rs"]
mod browser_tls;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
mod fixtures;
mod utils;

use anyhow::{ensure, Context as _};
use axum::{body::to_bytes, response::Response};
use browser_gateway::{AdmittedAccount, BrowserGateway, GATEWAY_SAN};
use browser_session_client::{check_status, error, safe_json, BrowserSession};
use fixtures::DbFixtures;
use iam_infra::repository::entity::{user_emails, users};
use reqwest::{Client, Method, StatusCode};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
    SqlErr,
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PROFILE: &str = "/api/me";
const PASSWORD: &str = "BrowserProfileTestPassword1!";
const AVATAR: &str = "https://avatars.example.test/profile.png";
const LEGACY_AVATAR: &str = "http://avatars.example.test/legacy.png";

struct ProfileApi {
    base: String,
    client: Client,
    gateway: BrowserGateway,
}

impl ProfileApi {
    async fn start() -> anyhow::Result<(common::TestFixture, Self)> {
        let (fixture, base, client) = Box::pin(browser_tls::setup_test_server_browser_tls_options(
            Arc::new(common::MockEventPublisher::new()),
            |config| config.auth.mesh.trusted_gateway_san = GATEWAY_SAN.into(),
            std::convert::identity,
        ))
        .await?;
        let gateway = BrowserGateway::for_listener(&base);
        Ok((
            fixture,
            Self {
                base,
                client,
                gateway,
            },
        ))
    }

    async fn browser(
        &self,
        email: &str,
        owner: Uuid,
    ) -> anyhow::Result<(BrowserSession, AdmittedAccount)> {
        let mut browser = BrowserSession::new(self.client.clone(), &self.base)?;
        let response = browser
            .signed(Method::POST, "password")
            .await?
            .json(&json!({"email": email, "password": PASSWORD}))
            .send()
            .await?;
        check_status(&response, StatusCode::OK, "password sign-in")?;
        browser.remember_cookies(&response)?;
        let response = browser.signed(Method::GET, "account").await?.send().await?;
        check_status(&response, StatusCode::OK, "browser account read")?;
        let account = AdmittedAccount::from_browser_read(&self.base, &safe_json(response).await?);
        assert_eq!(account.subject(), owner);
        Ok((browser, account))
    }

    async fn get(&self, account: &AdmittedAccount) -> anyhow::Result<Value> {
        profile_json(
            self.gateway
                .request(Method::GET, PROFILE, Some(account), None)
                .await,
        )
        .await
    }

    async fn patch(&self, account: &AdmittedAccount, body: Value) -> Response {
        self.gateway
            .request(Method::PATCH, PROFILE, Some(account), Some(body))
            .await
    }
}

async fn user_row(db: &DatabaseConnection, user: Uuid) -> anyhow::Result<users::Model> {
    users::Entity::find_by_id(user)
        .one(db)
        .await?
        .context("missing user")
}

async fn email_rows(
    db: &DatabaseConnection,
    user: Uuid,
) -> anyhow::Result<Vec<user_emails::Model>> {
    Ok(user_emails::Entity::find()
        .filter(user_emails::Column::UserId.eq(user))
        .order_by_asc(user_emails::Column::Id)
        .all(db)
        .await?)
}

async fn snapshot(
    db: &DatabaseConnection,
    user: Uuid,
) -> anyhow::Result<(users::Model, Vec<user_emails::Model>)> {
    Ok((user_row(db, user).await?, email_rows(db, user).await?))
}

async fn json_body(response: Response) -> anyhow::Result<Value> {
    let bytes = to_bytes(response.into_body(), 8192).await?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("expected profile JSON"))
}

async fn profile_json(response: Response) -> anyhow::Result<Value> {
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

async fn rejection(
    response: Response,
    status: StatusCode,
    code: &str,
    message: &str,
) -> anyhow::Result<()> {
    assert_eq!(response.status(), status);
    let value = json_body(response).await?;
    assert_eq!(value["error"]["status"], status.as_u16());
    assert_eq!(value["error"]["error_code"], code);
    assert_eq!(value["error"]["message"], message);
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn profile_partial_updates_keep_omitted_fields_and_other_accounts() -> anyhow::Result<()> {
    let (fixture, api) = Box::pin(ProfileApi::start()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let email = "profile-reader@example.invalid";
        let reader = DbFixtures::create_user_with_email_password(&db, email, PASSWORD, Some("reader")).await?;
        let other = DbFixtures::create_user_with_email_password(&db, "other-reader@example.invalid", PASSWORD, Some("otherreader")).await?;
        DbFixtures::user_email().user_id(reader.id()).email("secondary-reader@example.invalid")
            .with_verified(true).commit(db.clone()).await?;
        let mut legacy: users::ActiveModel = user_row(&db, reader.id()).await?.into();
        legacy.avatar_url = Set(Some(LEGACY_AVATAR.to_owned()));
        legacy.update(&*db).await?;
        let (_, account) = api.browser("secondary-reader@example.invalid", reader.id()).await?;
        let stored = snapshot(&db, reader.id()).await?;
        let other_stored = snapshot(&db, other.id()).await?;
        let original = json!({"id": reader.id(), "username": "reader", "email": email, "avatar_url": LEGACY_AVATAR});
        assert_eq!(api.get(&account).await?, original);
        assert_eq!(profile_json(api.patch(&account, json!({})).await).await?, original);
        ensure!(snapshot(&db, reader.id()).await? == stored, "empty patch writes nothing");

        for (patch, username, avatar) in [
            (json!({"username": "renamedreader"}), "renamedreader", Some(LEGACY_AVATAR)),
            (json!({"avatar_url": null}), "renamedreader", None),
            (json!({"avatar_url": AVATAR}), "renamedreader", Some(AVATAR)),
            (json!({"username": "renamedreader", "avatar_url": null}), "renamedreader", None),
            (json!({"username": "renamedagain", "avatar_url": AVATAR}), "renamedagain", Some(AVATAR)),
        ] {
            let expected = json!({"id": reader.id(), "username": username, "email": email, "avatar_url": avatar});
            assert_eq!(profile_json(api.patch(&account, patch).await).await?, expected);
            assert_eq!(api.get(&account).await?, expected);
            let (row, addresses) = snapshot(&db, reader.id()).await?;
            assert_eq!(row.username.as_deref(), Some(username));
            assert_eq!(row.avatar_url.as_deref(), avatar);
            ensure!(row.password_hash == stored.0.password_hash, "profile must not change credentials");
            assert_eq!(addresses, stored.1);
            ensure!(snapshot(&db, other.id()).await? == other_stored, "profile must not change a different user");
        }
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn invalid_profile_updates_leave_both_accounts_unchanged() -> anyhow::Result<()> {
    let (fixture, api) = Box::pin(ProfileApi::start()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "profile-validation@example.invalid";
            let user = DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("validation"),
            )
            .await?;
            let other = DbFixtures::create_user_with_email_password(
                &db,
                "profile-occupied@example.invalid",
                PASSWORD,
                Some("occupied"),
            )
            .await?;
            let (_, account) = api.browser(email, user.id()).await?;
            let prefix = "https://avatars.example.test/é";
            let max = format!("{prefix}{}", "a".repeat(2048 - prefix.len()));
            let saved = profile_json(api.patch(&account, json!({"avatar_url": max})).await).await?;
            assert_eq!(saved["avatar_url"], max);
            let before = snapshot(&db, user.id()).await?;
            let other_before = snapshot(&db, other.id()).await?;
            let mut invalid = vec![(
                json!({"username": "occupied", "avatar_url": AVATAR}),
                StatusCode::CONFLICT,
                "username_taken",
                "Username is already taken",
            )];
            invalid.extend(
                [
                    Value::Null,
                    json!("ab"),
                    json!("reader renamed"),
                    json!("12345"),
                    json!("reader!"),
                    json!("a".repeat(51)),
                ]
                .into_iter()
                .map(|username| {
                    (
                        json!({"username": username, "avatar_url": AVATAR}),
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid_username",
                        "Invalid username format",
                    )
                }),
            );
            let too_long = format!("{max}a");
            invalid.extend(
                [
                    "",
                    "/relative.png",
                    LEGACY_AVATAR,
                    "https://reader@avatars.example.test/avatar.png",
                    "https://reader:sample@avatars.example.test/avatar.png",
                    "https://",
                    &too_long,
                ]
                .into_iter()
                .map(|avatar| {
                    (
                        json!({"username": "renamed", "avatar_url": avatar}),
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid_avatar_url",
                        "Avatar must be an absolute HTTPS URL without user information",
                    )
                }),
            );
            invalid.extend(
                [
                    json!({"email": "replacement@example.invalid"}),
                    json!({"id": other.id()}),
                    json!({"user_id": other.id()}),
                    json!({"unexpected": null}),
                ]
                .into_iter()
                .map(|mut body| {
                    body["username"] = json!("renamed");
                    (
                        body,
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid_json_data",
                        "Invalid JSON data in request body",
                    )
                }),
            );
            for (patch, status, code, message) in invalid {
                rejection(api.patch(&account, patch).await, status, code, message).await?;
                ensure!(
                    snapshot(&db, user.id()).await? == before,
                    "denial must not partially save a profile"
                );
                ensure!(
                    snapshot(&db, other.id()).await? == other_before,
                    "denial must not change the other account"
                );
            }
            assert_eq!(api.get(&account).await?, saved);
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn username_claims_have_one_winner_and_the_writer_enforces_uniqueness() -> anyhow::Result<()>
{
    let (fixture, api) = Box::pin(ProfileApi::start()).await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let left_email = "profile-contender-left@example.invalid";
        let right_email = "profile-contender-right@example.invalid";
        let left = DbFixtures::create_user_with_email_password(&db, left_email, PASSWORD, Some("leftreader")).await?;
        let right = DbFixtures::create_user_with_email_password(&db, right_email, PASSWORD, Some("rightreader")).await?;
        let (_, first) = api.browser(left_email, left.id()).await?;
        let (_, second) = api.browser(right_email, right.id()).await?;
        let left_before = snapshot(&db, left.id()).await?;
        let right_before = snapshot(&db, right.id()).await?;
        let mut duplicate: users::ActiveModel = right_before.0.clone().into();
        duplicate.username = Set(Some("leftreader".into()));
        let failure = duplicate.update(&*db).await;
        assert!(matches!(failure, Err(ref error) if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_)))));
        ensure!(snapshot(&db, right.id()).await? == right_before);

        let body = json!({"username": "contested_name", "avatar_url": AVATAR});
        let (a, b) = tokio::join!(api.patch(&first, body.clone()), api.patch(&second, body));
        let (won, rejected, winner, unchanged) = match (a.status(), b.status()) {
            (StatusCode::OK, StatusCode::CONFLICT) => (a, b, &left_before, &right_before),
            (StatusCode::CONFLICT, StatusCode::OK) => (b, a, &right_before, &left_before),
            statuses => panic!("expected one successful claim and one conflict, got {statuses:?}"),
        };
        rejection(rejected, StatusCode::CONFLICT, "username_taken", "Username is already taken").await?;
        assert_eq!(profile_json(won).await?["id"], winner.0.id.to_string());
        ensure!(snapshot(&db, unchanged.0.id).await? == *unchanged);
        let (row, addresses) = snapshot(&db, winner.0.id).await?;
        assert_eq!(row.username.as_deref(), Some("contested_name"));
        assert_eq!(row.avatar_url.as_deref(), Some(AVATAR));
        assert_eq!(addresses, winner.1);
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn profile_admission_requires_a_live_browser_and_handles_missing_optional_fields(
) -> anyhow::Result<()> {
    let (fixture, api) = Box::pin(ProfileApi::start()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "profile-no-primary@example.invalid";
            let user = DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("noprimary"),
            )
            .await?;
            // The account can authenticate with this verified secondary address.
            // Remove the primary flag to represent a profile with no primary email.
            let mut address: user_emails::ActiveModel = email_rows(&db, user.id())
                .await?
                .pop()
                .context("missing verified email fixture")?
                .into();
            address.is_primary = Set(false);
            address.update(&*db).await?;
            let (mut browser, account) = api.browser(email, user.id()).await?;
            let (first, second) = tokio::try_join!(api.get(&account), api.get(&account))?;
            assert_eq!(first, second);
            assert_eq!(
                first,
                json!({"id": user.id(), "username": "noprimary", "email": null, "avatar_url": null})
            );

            let retired = rustycog::testing::http::jwt::create_rs256_jwt_token_with_issuer(
                user.id(),
                &api.base,
            );
            let before = snapshot(&db, user.id()).await?;
            for auth in [
                None,
                Some(format!("Bearer {retired}")),
                Some("Basic unsupported".into()),
                Some("Bearer malformed".into()),
            ] {
                for method in [Method::GET, Method::PATCH] {
                    let mut request = api
                        .client
                        .request(method.clone(), format!("{}{PROFILE}", api.base));
                    if method == Method::PATCH {
                        request = request.json(&json!({"username": "notadmitted"}));
                    }
                    if let Some(auth) = &auth {
                        request = request.header(reqwest::header::AUTHORIZATION, auth);
                    }
                    let denied = request.send().await?;
                    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                    assert!(denied.bytes().await?.is_empty());
                }
            }
            ensure!(snapshot(&db, user.id()).await? == before);
            let prepared = browser.signed(Method::GET, "account").await?;
            assert_eq!(
                users::Entity::delete_by_id(user.id())
                    .exec(&*db)
                    .await?
                    .rows_affected,
                1
            );
            error(
                prepared.send().await?,
                StatusCode::UNAUTHORIZED,
                "session_unavailable",
            )
            .await?;
            Ok(())
        }),
    )
    .await
}
