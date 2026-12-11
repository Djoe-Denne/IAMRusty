//! External provider credentials require both the admitted account and the
//! internal service capability. Exercise IAM's downstream boundary after a
//! real browser sign-in; the hosted suite exercises the actual gateway.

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

use anyhow::ensure;
use axum::{body::to_bytes, response::Response};
use browser_gateway::{AdmittedAccount, BrowserGateway, GATEWAY_SAN};
use browser_session_client::{check_status, safe_json, BrowserSession};
use fixtures::DbFixtures;
use iam_infra::repository::entity::users;
use reqwest::{header::HeaderMap, Client, Method, StatusCode};
use sea_orm::EntityTrait;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const CAPABILITY: &str = "iam-internal-test-token";
const PASSWORD: &str = "InternalProviderBrowserFixture1!";

struct FixtureApi {
    base: String,
    client: Client,
    gateway: BrowserGateway,
}

impl FixtureApi {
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

    async fn account(&self, email: &str, owner: Uuid) -> anyhow::Result<AdmittedAccount> {
        let mut browser = BrowserSession::new(self.client.clone(), &self.base)?;
        let signed_in = browser
            .signed(Method::POST, "password")
            .await?
            .json(&json!({"email": email, "password": PASSWORD}))
            .send()
            .await?;
        check_status(&signed_in, StatusCode::OK, "browser sign-in")?;
        browser.remember_cookies(&signed_in)?;
        let response = browser.signed(Method::GET, "account").await?.send().await?;
        check_status(&response, StatusCode::OK, "browser account read")?;
        let account = AdmittedAccount::from_browser_read(&self.base, &safe_json(response).await?);
        assert_eq!(account.subject(), owner);
        Ok(account)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        account: Option<&AdmittedAccount>,
        capability: Option<&str>,
    ) -> Response {
        let mut headers = HeaderMap::new();
        if let Some(capability) = capability {
            headers.insert(
                "x-iam-internal-token",
                capability.parse().expect("fixture header"),
            );
        }
        self.gateway
            .request_with_headers(method, path, account, None, headers)
            .await
    }
}

#[tokio::test]
#[serial_test::serial]
async fn token_and_revocation_are_scoped_to_the_admitted_account_and_provider() -> anyhow::Result<()>
{
    let (fixture, api) = Box::pin(FixtureApi::start()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let first_email = "provider-owner@example.invalid";
            let other_email = "provider-other@example.invalid";
            let first = DbFixtures::create_user_with_email_password(
                &db,
                first_email,
                PASSWORD,
                Some("providerowner"),
            )
            .await?;
            let other = DbFixtures::create_user_with_email_password(
                &db,
                other_email,
                PASSWORD,
                Some("providerother"),
            )
            .await?;
            let github = DbFixtures::provider_token()
                .arthur_github(first.id())
                .access_token("fixture-owner-github")
                .commit(db.clone())
                .await?;
            let gitlab = DbFixtures::provider_token()
                .alice_gitlab(first.id())
                .access_token("fixture-owner-gitlab")
                .commit(db.clone())
                .await?;
            let other_github = DbFixtures::provider_token()
                .bob_github(other.id())
                .access_token("fixture-other-github")
                .commit(db.clone())
                .await?;
            let first_account = api.account(first_email, first.id()).await?;
            let other_account = api.account(other_email, other.id()).await?;

            let read =
                |account, path| api.request(Method::POST, path, Some(account), Some(CAPABILITY));
            let (one, two, separate) = tokio::join!(
                read(&first_account, "/internal/GiThUb/token"),
                read(&first_account, "/internal/github/token"),
                read(&other_account, "/internal/github/token"),
            );
            assert_token(one, &github.model().access_token).await?;
            assert_token(two, &github.model().access_token).await?;
            assert_token(separate, &other_github.model().access_token).await?;
            assert_token(
                read(&first_account, "/internal/gitlab/token").await,
                &gitlab.model().access_token,
            )
            .await?;
            assert_error(
                read(&other_account, "/internal/gitlab/token").await,
                StatusCode::NOT_FOUND,
                "no_token_for_provider",
            )
            .await?;

            let response = api
                .request(
                    Method::DELETE,
                    "/internal/github/revoke",
                    Some(&first_account),
                    Some(CAPABILITY),
                )
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                body(response).await?,
                json!({"message": "Provider github token revoked successfully"})
            );
            assert!(!github.check(db.clone()).await?);
            assert!(other_github.check(db.clone()).await?);
            assert!(gitlab.check(db.clone()).await?);
            assert!(users::Entity::find_by_id(first.id())
                .one(&*db)
                .await?
                .is_some());
            assert_error(
                read(&first_account, "/internal/github/token").await,
                StatusCode::NOT_FOUND,
                "no_token_for_provider",
            )
            .await?;
            assert_error(
                api.request(
                    Method::DELETE,
                    "/internal/github/revoke",
                    Some(&first_account),
                    Some(CAPABILITY),
                )
                .await,
                StatusCode::NOT_FOUND,
                "no_token_for_provider",
            )
            .await?;

            let response = api
                .request(
                    Method::DELETE,
                    "/internal/gitlab/revoke",
                    Some(&first_account),
                    Some(CAPABILITY),
                )
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                body(response).await?,
                json!({"message": "Provider gitlab token revoked successfully"})
            );
            assert!(!gitlab.check(db.clone()).await?);
            assert!(other_github.check(db.clone()).await?);
            Ok(())
        }),
    )
    .await
}

#[tokio::test]
#[serial_test::serial]
async fn provider_operations_require_both_capabilities_and_reject_a_deleted_account(
) -> anyhow::Result<()> {
    let (fixture, api) = Box::pin(FixtureApi::start()).await?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let email = "provider-denial@example.invalid";
            let owner = DbFixtures::create_user_with_email_password(
                &db,
                email,
                PASSWORD,
                Some("providerdenial"),
            )
            .await?;
            let github = DbFixtures::provider_token()
                .arthur_github(owner.id())
                .commit(db.clone())
                .await?;
            let account = api.account(email, owner.id()).await?;
            let retired = rustycog::testing::http::jwt::create_rs256_jwt_token_with_issuer(
                owner.id(),
                &api.base,
            );
            for (method, action) in [(Method::POST, "token"), (Method::DELETE, "revoke")] {
                let path = format!("/internal/github/{action}");
                for capability in [None, Some("wrong-internal-token")] {
                    let denied = api
                        .request(method.clone(), &path, Some(&account), capability)
                        .await;
                    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
                    assert_no_credential(denied, &github.model().access_token).await?;
                }
                let denied = api
                    .request(method.clone(), &path, None, Some(CAPABILITY))
                    .await;
                assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                assert_no_credential(denied, &github.model().access_token).await?;

                for bearer in [&*retired, "malformed-credential"] {
                    let denied = api
                        .client
                        .request(method.clone(), format!("{}{path}", api.base))
                        .bearer_auth(bearer)
                        .header("x-iam-internal-token", CAPABILITY)
                        .send()
                        .await?;
                    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                    let text = denied.text().await?;
                    ensure!(
                        !text.contains("access_token")
                            && !text.contains(&github.model().access_token)
                    );
                }
                for provider in ["facebook", "twitter", "linkedin", "invalid"] {
                    let path = format!("/internal/{provider}/{action}");
                    let denied = api
                        .request(method.clone(), &path, Some(&account), Some(CAPABILITY))
                        .await;
                    assert_eq!(denied.status(), StatusCode::UNPROCESSABLE_ENTITY);
                    assert_no_credential(denied, &github.model().access_token).await?;
                }
                assert!(
                    github.check(db.clone()).await?,
                    "denials must leave the external credential intact"
                );
            }

            // A request already handed off by the gateway must still fail closed
            // if the user was removed before the IAM handler looks up credentials.
            assert_eq!(
                users::Entity::delete_by_id(owner.id())
                    .exec(&*db)
                    .await?
                    .rows_affected,
                1
            );
            for (method, path) in [
                (Method::POST, "/internal/github/token"),
                (Method::DELETE, "/internal/github/revoke"),
            ] {
                let denied = api
                    .request(method, path, Some(&account), Some(CAPABILITY))
                    .await;
                assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                assert_no_credential(denied, &github.model().access_token).await?;
            }
            Ok(())
        }),
    )
    .await
}

async fn body(response: Response) -> anyhow::Result<Value> {
    let bytes = to_bytes(response.into_body(), 8192).await?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("expected IAM response JSON"))
}

async fn assert_token(response: Response, expected: &str) -> anyhow::Result<()> {
    assert_eq!(response.status(), StatusCode::OK);
    let value = body(response).await?;
    ensure!(
        value["access_token"].as_str() == Some(expected),
        "wrong provider credential"
    );
    ensure!(value
        .get("expires_in")
        .is_some_and(|field| field.is_number() || field.is_null()));
    Ok(())
}

async fn assert_error(response: Response, status: StatusCode, code: &str) -> anyhow::Result<()> {
    assert_eq!(response.status(), status);
    let value = body(response).await?;
    assert_eq!(value["error"]["error_code"], code);
    ensure!(value.get("access_token").is_none());
    Ok(())
}

async fn assert_no_credential(response: Response, secret: &str) -> anyhow::Result<()> {
    let bytes = to_bytes(response.into_body(), 8192).await?;
    let text = std::str::from_utf8(&bytes)?;
    ensure!(
        !text.contains("access_token") && !text.contains(secret),
        "denial exposed a provider credential"
    );
    Ok(())
}
