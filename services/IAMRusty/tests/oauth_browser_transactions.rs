//! S6/C1 real IAM HTTP + PostgreSQL harness, outbound connector only is mocked.
//! Requires integration to expose fixture request inspection and a second app
//! sharing the first fixture's writer DB (not a cached first server).
#[path = "support/browser_flow.rs"]
mod browser_flow;
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
mod utils;

use common::setup_test_server;
use fixtures::{idp_connect::service::IdpConnectMockService, IdpConnectFixtures};
use iam_domain::port::repository::IdentityRepository;
use iam_infra::repository::SeaOrmIdentityRepository;
use reqwest::{Client, Response};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use url::Url;

fn browser_client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("browser client")
}

async fn start(client: &Client, base: &str, cookie: Option<&str>) -> (String, String) {
    let mut request = client.get(format!("{base}/api/auth/github/login"));
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let response = request.send().await.expect("OAuth BEGIN");
    assert_eq!(response.status(), 303);
    let cookie = response
        .headers()
        .get("set-cookie")
        .expect("browser binding cookie")
        .to_str()
        .expect("cookie header")
        .to_owned();
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Lax"));
    let authorization = Url::parse(
        response
            .headers()
            .get("location")
            .expect("authorize location")
            .to_str()
            .expect("location header"),
    )
    .expect("authorize URL");
    let state = authorization
        .query_pairs()
        .find(|(k, _)| k == "state")
        .expect("opaque state")
        .1
        .into_owned();
    let state_is_nonempty = !state.is_empty();
    assert!(state_is_nonempty, "authorize state must be nonempty");
    (
        state,
        cookie.split(';').next().expect("cookie pair").to_owned(),
    )
}

async fn callback(
    client: &Client,
    base: &str,
    route: &str,
    state: &str,
    cookie: Option<&str>,
) -> Response {
    let mut request = client
        .get(format!("{base}/api/auth/{route}"))
        .query(&[("code", "test_auth_code"), ("state", state)]);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    request
        .send()
        .await
        .unwrap_or_else(|_| panic!("OAuth callback transport failed (URL redacted)"))
}

async fn exchange_count(idp: &IdpConnectMockService) -> usize {
    let [_, complete, authorize_v1, token_v1, profile_v1] = idp.endpoint_counts().await;
    assert_eq!(
        [authorize_v1, token_v1, profile_v1],
        [0, 0, 0],
        "IAM must never fall back to legacy endpoints"
    );
    complete
}

async fn assert_denied_without_exchange(
    response: Response,
    idp: &IdpConnectMockService,
    before: usize,
) {
    assert_eq!(
        response.status(),
        400,
        "invalid browser transaction must be rejected by IAM"
    );
    let error: Value = response.json().await.expect("IAM error JSON");
    assert_eq!(error["error"]["error_code"], "invalid_state");
    assert!(error.get("access_token").is_none());
    assert!(error.get("refresh_token").is_none());
    assert_eq!(
        exchange_count(idp).await,
        before,
        "guard must reject before any connector complete call"
    );
}

#[tokio::test]
#[serial]
async fn browser_binding_provider_intention_expiry_and_replay_fail_before_connector() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
    seed_linked_arthur(fixture.db()).await;
    let idp = IdpConnectFixtures::service().await;
    idp.mock_github_happy_arthur().await;
    let client = browser_client();
    let (state, cookie) = start(&client, &base, None).await;
    let (_, other_cookie) = start(&client, &base, None).await;
    assert!(
        cookie != other_cookie,
        "different browsers must have different nonce bindings"
    );
    for (route, supplied_cookie) in [
        ("github/callback", None),
        ("github/callback", Some(other_cookie.as_str())),
        ("gitlab/callback", Some(cookie.as_str())),
        ("github/signup-callback", Some(cookie.as_str())),
        ("github/relink-callback", Some(cookie.as_str())),
    ] {
        let before = exchange_count(&idp).await;
        assert_denied_without_exchange(
            callback(&client, &base, route, &state, supplied_cookie).await,
            &idp,
            before,
        )
        .await;
    }
    let valid = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
    assert_eq!(
        valid.status(),
        200,
        "invalid attempts must not consume a valid transaction"
    );
    let before = exchange_count(&idp).await;
    assert_denied_without_exchange(
        callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
        &idp,
        before,
    )
    .await;
    let (expired, expired_cookie) = start(&client, &base, Some(&cookie)).await;
    // Expire the real persisted BEGIN row; don't fabricate a state or transaction.
    fixture.db().execute_raw(Statement::from_string(DatabaseBackend::Postgres,
        "UPDATE oauth_transactions SET expires_at = NOW() - INTERVAL '1 second' WHERE consumed_at IS NULL".to_owned()))
        .await.expect("expire transaction");
    let before = exchange_count(&idp).await;
    assert_denied_without_exchange(
        callback(
            &client,
            &base,
            "github/callback",
            &expired,
            Some(&expired_cookie),
        )
        .await,
        &idp,
        before,
    )
    .await;
    }).await;
}

#[tokio::test]
#[serial]
async fn two_tabs_share_browser_nonce_but_have_independent_consumable_transactions() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        seed_linked_arthur(fixture.db()).await;
        let idp = IdpConnectFixtures::service().await;
        idp.mock_github_happy_arthur().await;
        let client = browser_client();
        let (one, cookie) = start(&client, &base, None).await;
        let (two, same_cookie) = start(&client, &base, Some(&cookie)).await;
        assert!(
            cookie == same_cookie,
            "tabs must share the same browser binding"
        );
        assert_ne!(one, two);
        for state in [&one, &two] {
            assert_eq!(
                callback(&client, &base, "github/callback", state, Some(&cookie))
                    .await
                    .status(),
                200
            );
        }
        assert_eq!(
            exchange_count(&idp).await,
            2,
            "both tabs must complete independently"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn oauth_registration_returns_persisted_refresh_without_fixture_token_insertion() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let idp = IdpConnectFixtures::service().await;
        idp.mock_github_happy_arthur().await;
        let client = browser_client();
        let (state, cookie) = signup_start(&client, &base, &idp).await;
        let response = callback(
            &client,
            &base,
            "github/signup-callback",
            &state,
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status(), 202);
        let registration: Value = response.json().await.expect("OAuth registration JSON");
        let complete = confirm_signup(
            &client,
            &base,
            registration["preparation_token"]
                .as_str()
                .expect("Signup preparation"),
            "browseroauthuser",
            Some(&cookie),
        )
        .await;
        assert_eq!(complete.status(), 200);
        let tokens: Value = complete.json().await.expect("session JSON");
        let refresh = tokens["refresh_token"].as_str().expect("OAuth refresh");
        let hash = iam_domain::entity::token::RefreshToken::hash_token(refresh);
        let row = fixture
            .db()
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT COUNT(*) AS count FROM refresh_tokens WHERE token = $1 AND is_valid",
                [hash.into()],
            ))
            .await
            .expect("read issued session")
            .expect("count row");
        assert_eq!(row.try_get::<i64>("", "count").expect("count"), 1);
        assert_eq!(
            client
                .post(format!("{base}/api/token/refresh"))
                .json(&json!({"refresh_token": refresh}))
                .send()
                .await
                .expect("refresh OAuth-issued session")
                .status(),
            200
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn oauth_registration_completion_then_second_login_uses_configured_authority() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let idp = IdpConnectFixtures::service().await;
        idp.mock_github_happy_arthur().await;
        let client = browser_client();
        let before = exchange_count(&idp).await;
        let (registration_state, cookie) = signup_start(&client, &base, &idp).await;
        let registration = callback(&client, &base, "github/signup-callback", &registration_state, Some(&cookie)).await;
        assert!(registration.status() == 202, "initial OAuth registration not accepted");
        let registration: Value = registration.json().await.expect("registration JSON");
        let complete = confirm_signup(&client, &base, registration["preparation_token"].as_str()
            .expect("Signup preparation"), "secondoauthlogin", Some(&cookie)).await;
        assert!(complete.status() == 200, "registration completion failed");
        assert!(exchange_count(&idp).await == before + 1, "registration complete count mismatch");
        let (login_state, same_cookie) = start(&client, &base, Some(&cookie)).await;
        assert!(login_state != registration_state && same_cookie == cookie,
            "second login must use a new transaction and the same browser binding");
        let login = callback(&client, &base, "github/callback", &login_state, Some(&same_cookie)).await;
        assert!(login.status() == 200, "complete OAuth user must log in with configured authority");
        let session: Value = login.json().await.expect("login JSON");
        assert!(session["operation"] == "login", "unexpected OAuth operation");
        let access = session["access_token"].as_str().expect("access token present");
        let refresh = session["refresh_token"].as_str().expect("refresh token present");
        assert!(!access.is_empty() && !refresh.is_empty(), "session tokens absent");
        let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
            .expect("test authority configuration");
        let jwks = client.get(format!("{base}/.well-known/jwks.json"))
            .send().await.expect("public JWKS request");
        assert!(jwks.status() == 200, "JWKS unavailable");
        let jwks = jwks.text().await.expect("public JWKS");
        let verifier = rustycog::http::UserIdExtractor::from_inline_jwks(&jwks, Some(&config.jwt.audience))
            .expect("configured verifier");
        let principal = verifier.extract_principal(access).await
            .unwrap_or_else(|_| panic!("login access signature or authority refused"));
        assert!(principal.iss == config.jwt.platform_issuer()
            && session["user"]["id"] == principal.sub.to_string(), "login principal mismatch");
        let hash = iam_domain::entity::token::RefreshToken::hash_token(refresh);
        let row = fixture.db().query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM refresh_tokens WHERE token = $1 AND user_id = $2 AND is_valid",
            [hash.into(), principal.sub.into()],
        )).await.expect("persisted session query").expect("session count row");
        assert!(row.try_get::<i64>("", "count").expect("count") == 1, "login refresh not persisted");
        assert!(exchange_count(&idp).await == before + 2, "second login must complete once");
        let after = exchange_count(&idp).await;
        for (route, consumed) in [("github/signup-callback", &registration_state), ("github/callback", &login_state)] {
            assert_denied_without_exchange(
                callback(&client, &base, route, consumed, Some(&same_cookie)).await,
                &idp, after,
            ).await;
        }
    }).await;
}

#[tokio::test]
#[serial]
async fn replica_race_consumes_the_browser_transaction_once() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, Box::pin(async {
    seed_linked_arthur(fixture.db()).await;
    // Integration API must construct a distinct app/listener against this writer DB;
    // returning the harness singleton URL would invalidate the replica proof.
    let (replica, _) = Box::pin(common::setup_test_replica(&fixture))
        .await
        .expect("second IAM replica");
    assert_ne!(base, replica, "replica must have a distinct listener");
    let idp = IdpConnectFixtures::service().await;
    idp.mock_github_happy_arthur().await;
    let client = browser_client();
    let (state, cookie) = start(&client, &base, None).await;
    let (one, two) = tokio::join!(
        callback(&client, &base, "github/callback", &state, Some(&cookie)),
        callback(&client, &replica, "github/callback", &state, Some(&cookie))
    );
    let mut statuses = [one.status().as_u16(), two.status().as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400]);
    assert_eq!(
        exchange_count(&idp).await,
        1,
        "only the committed consumer may complete"
    );
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let row = fixture.db().query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS count FROM oauth_transactions WHERE state_hash=$1 AND consumed_at IS NOT NULL AND pkce_verifier IS NULL AND authentication_nonce IS NULL", [hash.into()]))
        .await.expect("read committed consumption").expect("count row");
    assert_eq!(row.try_get::<i64>("", "count").expect("count"), 1);
    })).await;
}

#[tokio::test]
#[serial]
async fn relink_start_requires_platform_auth_but_bound_callback_needs_no_bearer() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
    let client = browser_client();
    let idp = IdpConnectFixtures::service().await;
    idp.mock_github_happy_bob().await;
    let signup = client
        .post(format!("{base}/api/auth/signup"))
        .json(&json!({"email": "browser-relink@example.com", "password": "BrowserRelink1a!"}))
        .send()
        .await
        .expect("signup");
    assert_eq!(signup.status(), 202);
    let signup: Value = signup.json().await.expect("signup JSON");
    // The account contract issues access/refresh only after email verification.
    // This test targets browser binding, not delivery of the verification email.
    let verified = fixture.db().execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE user_emails SET is_verified=true WHERE email=$1",
        ["browser-relink@example.com".into()],
    )).await.expect("verified platform-account fixture");
    assert_eq!(verified.rows_affected(), 1);
    let complete = client.post(format!("{base}/api/auth/complete-registration"))
        .json(&json!({"registration_token": signup["registration_token"], "username": "browserrelink"}))
        .send().await.expect("complete");
    assert_eq!(complete.status(), 200);
    let complete: Value = complete.json().await.expect("account JSON");
    let user: uuid::Uuid = complete["user"]["id"]
        .as_str()
        .expect("user id")
        .parse()
        .expect("UUID");
    let token = complete["access_token"]
        .as_str()
        .expect("platform access token");
    assert!(!token.is_empty(), "verified account must receive an access token");
    let before = idp.received_requests().await.len();
    assert_eq!(
        client
            .get(format!("{base}/api/auth/github/relink-start"))
            .send()
            .await
            .expect("unauthorized START")
            .status(),
        401
    );
    assert_eq!(
        idp.received_requests().await.len(),
        before,
        "START must reject before authorize call"
    );
    let link = client
        .get(format!("{base}/api/auth/github/link"))
        .bearer_auth(token)
        .send()
        .await
        .expect("authorized Link START");
    assert_eq!(link.status(), 303);
    let link_cookie = link
        .headers()
        .get("set-cookie")
        .expect("Link cookie")
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    let link_url = Url::parse(
        link.headers()
            .get("location")
            .expect("Link redirect")
            .to_str()
            .expect("redirect header"),
    )
    .expect("Link authorize URL");
    let link_state = link_url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .expect("Link state")
        .1
        .into_owned();
    assert_eq!(
        callback(
            &client,
            &base,
            "github/callback",
            &link_state,
            Some(&link_cookie)
        )
        .await
        .status(),
        200
    );
    let begun = client
        .get(format!("{base}/api/auth/github/relink-start"))
        .bearer_auth(token)
        .send()
        .await
        .expect("authorized START");
    assert_eq!(begun.status(), 200);
    let cookie = begun
        .headers()
        .get("set-cookie")
        .expect("browser cookie")
        .to_str()
        .expect("cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    let begun: Value = begun.json().await.expect("START JSON");
    let authorization = Url::parse(begun["auth_url"].as_str().expect("auth URL")).expect("URL");
    let state = authorization
        .query_pairs()
        .find(|(k, _)| k == "state")
        .expect("state")
        .1
        .into_owned();
    let before = exchange_count(&idp).await;
    assert_denied_without_exchange(
        callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
        &idp,
        before,
    )
    .await;
    // Deliberately NO Authorization header on the browser return.
    let completed = callback(
        &client,
        &base,
        "github/relink-callback",
        &state,
        Some(&cookie),
    )
    .await;
    assert_eq!(completed.status(), 200);
    let linked = fixture.db().query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS count FROM provider_tokens WHERE user_id = $1 AND provider = 'github'", [user.into()]))
        .await.expect("read canonical target link").expect("count row");
    assert_eq!(linked.try_get::<i64>("", "count").expect("count"), 1);
    let before = exchange_count(&idp).await;
    assert_denied_without_exchange(
        callback(
            &client,
            &base,
            "github/relink-callback",
            &state,
            Some(&cookie),
        )
        .await,
        &idp,
        before,
    )
    .await;
    }).await;
}

async fn mock_writer_observed_flow(
    idp: &IdpConnectMockService,
    writer: std::sync::Arc<sea_orm::DatabaseConnection>,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    // G1/G2/G8: observe real writer state inside each signed responder,
    // before its HTTP response lets IAM advance to the next phase.
    let context = std::sync::Arc::new(std::sync::Mutex::new(None));
    let begin_context = context.clone();
    let db = writer.clone();
    let runtime = tokio::runtime::Handle::current();
    idp.mock_authorize_observed("github", move |request| {
            let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(request.state.as_bytes()).to_vec();
            let row = std::thread::scope(|scope| scope.spawn(|| runtime.block_on(db.query_one_raw(
                Statement::from_sql_and_values(DatabaseBackend::Postgres,
                    "SELECT id,authentication_nonce,pkce_verifier,redirect_uri,consumed_at IS NULL AS pending FROM oauth_transactions WHERE state_hash=$1", [hash.into()])
            ))).join().expect("authorize observer joined"))
                .expect("observe durable BEGIN").expect("persisted before authorize");
            let id: uuid::Uuid = row.try_get("", "id").expect("transaction id");
            let nonce: String = row.try_get("", "authentication_nonce").expect("durable nonce");
            let verifier: String = row.try_get("", "pkce_verifier").expect("durable verifier");
            let redirect: String = row.try_get("", "redirect_uri").expect("durable redirect");
            assert!(row.try_get::<bool>("", "pending").expect("pending"));
            assert!(nonce == request.nonce, "authorize must forward the exact durable nonce");
            assert!(redirect == request.redirect_uri, "authorize redirect binding");
            let matches_expected = request.code_challenge_method.as_deref() == Some("S256");
            assert!(matches_expected, "authorize challenge method must match");
            assert!(request.code_challenge.as_deref() == Some(URL_SAFE_NO_PAD.encode(
                iam_domain::entity::oauth_transaction::hash_oauth_bytes(verifier.as_bytes())
            ).as_str()), "authorize must forward the durable S256 challenge");
            *begin_context.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((id, nonce, verifier, redirect));
        }).await;
    let complete_context = context;
    let db = writer;
    let runtime = tokio::runtime::Handle::current();
    let observed_complete = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completed = observed_complete.clone();
    idp.mock_complete_with("github", move |request| {
            let context = complete_context.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (id, nonce, verifier, redirect) = context.as_ref().expect("authorize observed first");
            assert!(request.expected_nonce == *nonce, "complete must use the original writer nonce");
            assert!(request.code_verifier.as_deref() == Some(verifier.as_str()), "complete must use the original verifier");
            assert!(request.redirect_uri == *redirect && request.code == "test_auth_code", "complete context binding");
            let id = *id;
            drop(context);
            let row = std::thread::scope(|scope| scope.spawn(|| runtime.block_on(db.query_one_raw(
                Statement::from_sql_and_values(DatabaseBackend::Postgres,
                    "SELECT consumed_at IS NOT NULL AND authentication_nonce IS NULL AND pkce_verifier IS NULL AS purged FROM oauth_transactions WHERE id=$1", [id.into()])
            ))).join().expect("complete observer joined"))
                .expect("observe committed consumption").expect("consumed row");
            assert!(row.try_get::<bool>("", "purged").expect("double purge"), "commit and double purge must be visible before complete responds");
            completed.store(true, std::sync::atomic::Ordering::SeqCst);
            wiremock::ResponseTemplate::new(200).set_body_json(idp_connect_contract::dto::ProviderAuthentication {
                tokens: fixtures::idp_connect::resources::success_tokens(),
                profile: fixtures::idp_connect::resources::github_arthur(),
            })
        }).await;
    observed_complete
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn pkce_s256_survives_connector_authorize_and_complete() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let (fixture, base, _) = Box::pin(common::setup_test_server_with_pkce())
        .await
        .expect("PKCE-enabled IAM harness");
    fixture_cleanup::run(&fixture, async {
        seed_linked_arthur(fixture.db()).await;
        let idp = IdpConnectFixtures::service().await;
        let observed_complete = mock_writer_observed_flow(&idp, fixture.db()).await;
        let client = browser_client();
        let begin = client
            .get(format!("{base}/api/auth/github/login"))
            .send()
            .await
            .expect("PKCE BEGIN");
        assert_eq!(begin.status(), 303);
        let cookie = begin
            .headers()
            .get("set-cookie")
            .expect("browser cookie")
            .to_str()
            .expect("cookie header")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_owned();
        let browser_url = Url::parse(
            begin
                .headers()
                .get("location")
                .expect("browser authorize URL")
                .to_str()
                .expect("location header"),
        )
        .expect("URL");
        let browser_params: std::collections::HashMap<_, _> =
            browser_url.query_pairs().into_owned().collect();
        let state = browser_params.get("state").expect("opaque state");
        assert_eq!(
            browser_params
                .get("code_challenge_method")
                .map(String::as_str),
            Some("S256"),
            "receiver must not drop PKCE from the browser authorization URL"
        );
        assert_eq!(
            callback(&client, &base, "github/callback", state, Some(&cookie))
                .await
                .status(),
            200
        );
        let requests = idp.received_requests().await;
        let authorize = requests
            .iter()
            .find(|request| request.url.path().ends_with("/authorize"))
            .expect("authorize collaborator call");
        let exchange = requests
            .iter()
            .find(|request| request.url.path().ends_with("/v2/complete"))
            .expect("complete collaborator call");
        let authorize: Value = serde_json::from_slice(&authorize.body).expect("authorize DTO");
        let exchange: Value = serde_json::from_slice(&exchange.body).expect("complete DTO");
        let verifier = exchange["code_verifier"]
            .as_str()
            .expect("PKCE verifier must not be silently ignored");
        assert!((43..=128).contains(&verifier.len()));
        assert_eq!(authorize["code_challenge_method"], "S256");
        assert_eq!(
            authorize["code_challenge"],
            URL_SAFE_NO_PAD.encode(iam_domain::entity::oauth_transaction::hash_oauth_bytes(
                verifier.as_bytes()
            ))
        );
        assert_eq!(authorize["redirect_uri"], exchange["redirect_uri"]);
        assert!(
            authorize.get("code_verifier").is_none(),
            "START must not expose the verifier"
        );
        assert!(authorize["nonce"]
            .as_str()
            .is_some_and(|nonce| nonce.len() == 43));
        assert!(
            authorize["nonce"] == exchange["expected_nonce"],
            "complete must use the persisted START nonce"
        );
        assert_eq!(exchange_count(&idp).await, 1);
        assert!(
            observed_complete.load(std::sync::atomic::Ordering::SeqCst),
            "complete responder must observe committed double purge"
        );
        assert!(
            browser_params
                .get("code_challenge")
                .is_some_and(|value| authorize["code_challenge"].as_str() == Some(value.as_str())),
            "browser and connector must carry the same S256 challenge"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn stored_target_and_redirect_mismatch_deny_but_query_cannot_retarget_consumed_capability() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let owner = fixtures::DbFixtures::user()
        .arthur()
        .commit(db.clone())
        .await
        .expect("authorized account");
    let attacker = fixtures::DbFixtures::user()
        .bob()
        .commit(db.clone())
        .await
        .expect("other account");
    let idp = IdpConnectFixtures::service().await;
    idp.mock_github_happy_arthur().await;
    let client = browser_client();
    let (state, cookie) = browser_flow::link(&client, &base, "github", owner.id(), &idp).await;
    let state_hash =
        iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let original = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT redirect_uri FROM oauth_transactions WHERE state_hash=$1",
            [state_hash.clone().into()],
        ))
        .await
        .expect("actual BEGIN binding")
        .expect("BEGIN row")
        .try_get::<String>("", "redirect_uri")
        .expect("redirect binding");
    let changed = db
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE oauth_transactions SET target_user_id=$2 WHERE state_hash=$1",
            [state_hash.clone().into(), attacker.id().into()],
        ))
        .await
        .expect("target mismatch arrangement");
    assert_eq!(changed.rows_affected(), 1);
    let before = exchange_count(&idp).await;
    assert_denied_without_exchange(
        callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
        &idp,
        before,
    )
    .await;
    db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "UPDATE oauth_transactions SET target_user_id=$2,redirect_uri='https://attacker.example/callback' WHERE state_hash=$1", [state_hash.clone().into(), owner.id().into()]))
        .await.expect("redirect mismatch arrangement");
    assert_denied_without_exchange(
        callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
        &idp,
        before,
    )
    .await;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE oauth_transactions SET redirect_uri=$2 WHERE state_hash=$1",
        [state_hash.into(), original.into()],
    ))
    .await
    .expect("restore actual binding");
    let attacker_id = attacker.id().to_string();
    let result = client
        .get(format!("{base}/api/auth/github/callback"))
        .header("cookie", &cookie)
        .query(&[
            ("code", "test_auth_code"),
            ("state", state.as_str()),
            ("user_id", attacker_id.as_str()),
            ("redirect_uri", "https://attacker.example/callback"),
        ])
        .send()
        .await
        .unwrap_or_else(|_| panic!("callback transport failed (URL redacted)"));
    assert_eq!(
        result.status(),
        200,
        "query cannot override the consumed target/configured redirect"
    );
    let result: Value = result.json().await.expect("link response");
    assert_eq!(result["user"]["id"], owner.id().to_string());
    let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT COUNT(*) FILTER (WHERE user_id=$1) AS owner, COUNT(*) FILTER (WHERE user_id=$2) AS attacker FROM provider_tokens WHERE provider='github'",
        [owner.id().into(), attacker.id().into()])).await.expect("canonical mutation target").expect("count row");
    assert_eq!(row.try_get::<i64>("", "owner").expect("owner links"), 1);
    assert_eq!(
        row.try_get::<i64>("", "attacker").expect("attacker links"),
        0
    );
    }).await;
}

#[tokio::test]
#[serial]
async fn writer_consume_failure_is_unavailable_and_has_no_connector_call_or_consumption() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    seed_linked_arthur(db.clone()).await;
    let idp = IdpConnectFixtures::service().await;
    idp.mock_github_happy_arthur().await;
    let client = browser_client();
    let (state, cookie) = start(&client, &base, None).await;
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let original = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id, authentication_nonce, pkce_verifier FROM oauth_transactions WHERE state_hash=$1",
            [hash.into()],
        ))
        .await
        .expect("actual transaction")
        .expect("BEGIN row");
    let id: uuid::Uuid = original.try_get("", "id").expect("ID");
    let nonce: String = original.try_get("", "authentication_nonce").expect("original durable nonce");
    let verifier: Option<String> = original.try_get("", "pkce_verifier").expect("original verifier");
    let name = format!("test_consume_{}", uuid::Uuid::new_v4().simple());
    db.execute_unprepared(&format!("CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.id='{id}' THEN RAISE EXCEPTION 'SentinelABC-fixed-test-storage-payload'; END IF; RETURN NEW; END $$"))
        .await.expect("fixture-owned failure seam");
    let installed = db.execute_unprepared(&format!("CREATE TRIGGER {name} BEFORE UPDATE ON oauth_transactions FOR EACH ROW EXECUTE FUNCTION {name}()")).await;
    if installed.is_err() {
        db.execute_unprepared(&format!("DROP FUNCTION {name}()"))
            .await
            .expect("cleanup unused seam");
        panic!("could not install fixture-owned consume failure seam");
    }
    let before = exchange_count(&idp).await;
    let response = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
    db.execute_unprepared(&format!(
        "DROP TRIGGER {name} ON oauth_transactions; DROP FUNCTION {name}()"
    ))
    .await
    .expect("remove fixture seam before assertions");
    assert_eq!(response.status(), 503);
    let body = response.text().await.expect("generic error body");
    assert!(!body.contains("SentinelABC"));
    assert!(!body.contains(&state));
    assert!(!body.contains(&cookie));
    let body: Value = serde_json::from_str(&body).expect("generic error JSON");
    assert_eq!(body["error"]["error_code"], "oauth_transaction_unavailable");
    assert_eq!(exchange_count(&idp).await, before);
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT consumed_at IS NULL AS untouched, authentication_nonce=$2 AND pkce_verifier IS NOT DISTINCT FROM $3 AS secrets_retained FROM oauth_transactions WHERE id=$1",
            [id.into(), nonce.into(), verifier.into()],
        ))
        .await
        .expect("rollback consume")
        .expect("BEGIN row retained");
    assert!(row.try_get::<bool>("", "untouched").expect("untouched"));
    assert!(row.try_get::<bool>("", "secrets_retained").expect("original nonce and verifier retained after rollback"));
    assert_eq!(
        callback(&client, &base, "github/callback", &state, Some(&cookie))
            .await
            .status(),
        200,
        "storage failure must rollback and permit a later committed consume"
    );
    }).await;
}

// G5/G6/G7: compare durable business rows, not only counts. Never print this
// snapshot on assertion failure: it includes fixture token values.
async fn business_snapshot(db: &sea_orm::DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT jsonb_build_object(
            'users',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM users t),
            'emails',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM user_emails t),
            'providers',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM provider_tokens t),
            'sessions',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb) FROM refresh_tokens t)
        )::text AS snapshot".to_owned()))
        .await.expect("business snapshot").expect("snapshot row")
        .try_get("", "snapshot").expect("snapshot JSON")
}

fn assert_snapshot_unchanged(actual: &str, expected: &str) {
    #[derive(PartialEq, Eq)]
    struct RedactedSnapshot<'a>(&'a str);

    impl std::fmt::Debug for RedactedSnapshot<'_> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("[redacted business snapshot]")
        }
    }

    assert_eq!(
        RedactedSnapshot(actual),
        RedactedSnapshot(expected),
        "business rows must remain unchanged"
    );
}

async fn assert_consumed_and_purged(db: &sea_orm::DatabaseConnection, state: &str) {
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT consumed_at IS NOT NULL AND authentication_nonce IS NULL AND pkce_verifier IS NULL AS purged FROM oauth_transactions WHERE state_hash=$1", [hash.into()]))
        .await.expect("consumption snapshot").expect("transaction retained");
    assert!(
        row.try_get::<bool>("", "purged").expect("double purge"),
        "refusal must leave the transaction consumed and both secrets purged"
    );
}

async fn mock_refusal_after_committed_consume(
    idp: &IdpConnectMockService,
    writer: std::sync::Arc<sea_orm::DatabaseConnection>,
    state: &str,
    incomplete: bool,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let original = writer.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT id,authentication_nonce,pkce_verifier,redirect_uri FROM oauth_transactions WHERE state_hash=$1 AND consumed_at IS NULL", [hash.into()]))
        .await.expect("original BEGIN context").expect("pending transaction");
    let id: uuid::Uuid = original.try_get("", "id").expect("transaction id");
    let nonce: String = original
        .try_get("", "authentication_nonce")
        .expect("original nonce");
    let verifier: Option<String> = original
        .try_get("", "pkce_verifier")
        .expect("original verifier");
    let redirect: String = original
        .try_get("", "redirect_uri")
        .expect("original redirect");
    let observed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let receipt = observed.clone();
    let runtime = tokio::runtime::Handle::current();
    idp.mock_complete_with("github", move |request| {
        assert!(request.expected_nonce == nonce && request.code_verifier.as_deref() == verifier.as_deref(), "complete must use the original consumed secrets");
        assert!(request.redirect_uri == redirect && request.code == "test_auth_code", "complete context must stay bound");
        let row = std::thread::scope(|scope| scope.spawn(|| runtime.block_on(writer.query_one_raw(
            Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT consumed_at IS NOT NULL AND authentication_nonce IS NULL AND pkce_verifier IS NULL AS purged FROM oauth_transactions WHERE id=$1", [id.into()])
        ))).join().expect("refusal observer joined"))
            .expect("committed consumption before refusal").expect("transaction retained");
        assert!(row.try_get::<bool>("", "purged").expect("double purge"), "commit and double purge must precede every refusal response");
        receipt.store(true, std::sync::atomic::Ordering::SeqCst);
        if incomplete {
            wiremock::ResponseTemplate::new(200).set_body_json(json!({"tokens": fixtures::idp_connect::resources::success_tokens()}))
        } else {
            wiremock::ResponseTemplate::new(401)
        }
    }).await;
    observed
}

/// G5: a provider refusal or a tokens-only DTO cannot create a partial identity,
/// overwrite existing tokens, mint a session, or make a callback replayable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn complete_refusal_and_tokens_without_profile_have_no_effect_for_login_link_relink() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("existing owner");
        fixtures::DbFixtures::user_email().arthur_primary(owner.id()).commit(db.clone()).await.expect("owner email");
        fixtures::DbFixtures::provider_token().arthur_github(owner.id()).access_token("old_github_token_123")
            .commit(db.clone()).await.expect("tokens to preserve");
        let link_target = fixtures::DbFixtures::user().bob().commit(db.clone()).await.expect("link target");
        fixtures::DbFixtures::user_email().bob_primary(link_target.id()).commit(db.clone()).await.expect("target email");
        let idp = IdpConnectFixtures::service().await;
        let client = browser_client();
        for incomplete in [false, true] {
            for operation in ["login", "link", "relink"] {
                idp.reset().await;
                let (state, cookie) = match operation {
                    "login" => browser_flow::login(&client, &base, "github", &idp).await,
                    "link" => browser_flow::link(&client, &base, "github", link_target.id(), &idp).await,
                    _ => browser_flow::relink(&client, &base, "github", owner.id(), &idp).await,
                };
                let refused = mock_refusal_after_committed_consume(&idp, db.clone(), &state, incomplete).await;
                let before = business_snapshot(&db).await;
                let route = if operation == "relink" { "github/relink-callback" } else { "github/callback" };
                let response = callback(&client, &base, route, &state, Some(&cookie)).await;
                // G5 fixes refusal + no effects, not a new status/phase mapping.
                // Historical exact-status tests remain unchanged separately.
                assert!(response.status().is_client_error() || response.status().is_server_error(), "complete failure must deny {operation}, not mint credentials");
                let body: Value = response.json().await.expect("generic refusal JSON");
                for credential in ["access_token", "refresh_token", "registration_token", "user"] {
                    assert!(body.get(credential).is_none(), "refusal must not expose {credential}");
                }
                assert!(business_snapshot(&db).await == before, "complete refusal mutated business rows for {operation}");
                assert!(refused.load(std::sync::atomic::Ordering::SeqCst), "the intended refusal must be reached after HMAC/DTO validation, not a fixture prerequisite failure");
                assert_consumed_and_purged(&db, &state).await;
                assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
                assert_denied_without_exchange(callback(&client, &base, route, &state, Some(&cookie)).await, &idp, 1).await;
                assert!(business_snapshot(&db).await == before, "replay mutated business rows for {operation}");
            }
        }
    }).await;
}

/// G6/G7: no-email is allowed for LINK/RELINK. RELINK may replace the opaque ID.
#[tokio::test]
#[serial]
async fn no_email_allows_link_and_relink() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("owner");
        let email = fixtures::DbFixtures::user_email().arthur_primary(owner.id()).commit(db.clone()).await.expect("primary email");
        let idp = IdpConnectFixtures::service().await;
        let client = browser_client();
        let mut profile = fixtures::idp_connect::resources::github_arthur();
        profile.email = None;
        profile.email_verified = false;
        for operation in ["link", "relink"] {
            idp.reset().await;
            let mut tokens = fixtures::idp_connect::resources::success_tokens();
            if operation == "relink" {
                // §5: do not add equality-of-old/new-sub policy to RELINK.
                profile.id = "00012345".to_owned();
                tokens.access_token = "new_github_relink_token_123".to_owned();
            }
            idp.mock_complete_success("github", tokens.clone(), profile.clone()).await;
            let (state, cookie) = if operation == "link" {
                browser_flow::link(&client, &base, "github", owner.id(), &idp).await
            } else {
                browser_flow::relink(&client, &base, "github", owner.id(), &idp).await
            };
            let route = if operation == "link" { "github/callback" } else { "github/relink-callback" };
            let result = callback(&client, &base, route, &state, Some(&cookie)).await;
            assert_eq!(result.status(), 200, "{operation} without provider email remains permitted");
            let result: Value = result.json().await.expect("link result");
            assert_eq!(result["user"]["id"], owner.id().to_string());
            assert_eq!(result["new_email_added"], false);
            assert!(owner.check(db.clone()).await.expect("owner unchanged"));
            assert!(email.check(db.clone()).await.expect("primary email preserved"));
            let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT provider_user_id=$2 AND access_token=$3 AS expected FROM provider_tokens WHERE user_id=$1 AND provider='github'",
                [owner.id().into(), profile.id.clone().into(), tokens.access_token.into()]))
                .await.expect("link contents").expect("persisted link");
            assert!(row.try_get::<bool>("", "expected").expect("exact link"), "opaque ID and tokens must be preserved exactly");
            assert_consumed_and_purged(&db, &state).await;
            assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        }
    }).await;
}

/// G2/G3, contract §4 Q2: valid browser bindings do not rescue legacy/corrupt
/// nonce rows. Consume and purge first, then deny without calling Connect.
#[tokio::test]
#[serial]
async fn legacy_or_corrupt_nonce_is_consumed_and_double_purged_without_complete_or_replay() {
    let (fixture, base, _) = Box::pin(common::setup_test_server_with_pkce())
        .await
        .expect("PKCE IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let idp = IdpConnectFixtures::service().await;
        let client = browser_client();
        for nonce in [None, Some(""), Some("not-a-canonical-authentication-nonce")] {
            idp.reset().await;
            idp.mock_github_happy_arthur().await;
            let (state, cookie) = start(&client, &base, None).await;
            let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
            let changed = db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "UPDATE oauth_transactions SET authentication_nonce=$2 WHERE state_hash=$1 AND consumed_at IS NULL AND pkce_verifier IS NOT NULL",
                [hash.into(), nonce.map(str::to_owned).into()])).await.expect("legacy/corrupt row arrangement");
            assert_eq!(changed.rows_affected(), 1, "arrange exactly the persisted PKCE transaction");
            let before = business_snapshot(&db).await;
            assert_denied_without_exchange(callback(&client, &base, "github/callback", &state, Some(&cookie)).await, &idp, 0).await;
            assert_consumed_and_purged(&db, &state).await;
            assert_denied_without_exchange(callback(&client, &base, "github/callback", &state, Some(&cookie)).await, &idp, 0).await;
            assert_eq!(idp.endpoint_counts().await, [1, 0, 0, 0, 0]);
            assert!(business_snapshot(&db).await == before, "legacy refusal must not mutate accounts, tokens, emails or sessions");
        }
    }).await;
}

#[tokio::test]
#[serial]
async fn linked_identity_signs_in_without_provider_email() {
    assert_linked_login_preserves_addresses_and_links(&[(None, false)]).await;
}

/// An exact link still wins when the provider returns another account's address.
#[tokio::test]
#[serial]
async fn linked_identity_keeps_its_uuid_when_provider_email_changes_to_another_accounts_email() {
    assert_linked_login_preserves_addresses_and_links(&[
        (Some("bob@example.com"), true),
        (Some("bob@example.com"), false),
    ])
    .await;
}

#[tokio::test]
#[serial]
async fn unlinked_login_refuses_verified_registered_address() {
    assert_unlinked_login_refused("arthur@example.com").await;
}

#[tokio::test]
#[serial]
async fn unlinked_login_refuses_available_address() {
    assert_unlinked_login_refused("available@example.com").await;
}

async fn assert_unlinked_login_refused(provider_email: &str) {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = fixtures::DbFixtures::user()
                .arthur()
                .commit(db.clone())
                .await
                .expect("complete account");
            fixtures::DbFixtures::user_email()
                .arthur_primary(owner.id())
                .commit(db.clone())
                .await
                .expect("verified registered address");
            let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
                .expect("test authority configuration");
            SeaOrmIdentityRepository::new(db.clone())
                .ensure_platform_identity(owner.id(), &config.jwt.platform_issuer())
                .await
                .expect("canonical platform identity");

            // No provider link is seeded for this normalized subject.
            let idp = IdpConnectFixtures::service().await;
            let mut profile = fixtures::idp_connect::resources::github_arthur();
            profile.email = Some(provider_email.to_owned());
            profile.email_verified = true;
            let delivered = mock_delivered_authentication(
                &idp,
                fixtures::idp_connect::resources::success_tokens(),
                profile,
            )
            .await;
            let client = browser_client();
            let (state, cookie) = browser_flow::login(&client, &base, "github", &idp).await;
            let before = business_snapshot(&db).await;
            let response = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
            assert!(
                delivered.load(std::sync::atomic::Ordering::SeqCst),
                "unlinked LOGIN must reach the successful v2 completion responder"
            );
            assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);

            let status = response.status();
            assert!(
                status.is_client_error(),
                "unlinked LOGIN must be refused; got {status}"
            );
            let body: Value = response.json().await.expect("LOGIN refusal JSON");
            for field in ["access_token", "refresh_token", "registration_token"] {
                assert!(
                    body.get(field).is_none(),
                    "unlinked LOGIN must not return {field}"
                );
            }
            assert!(
                body["operation"] != "registration_required" && body["requires_username"] != true,
                "unlinked LOGIN must not offer registration continuation"
            );
            assert!(
                business_snapshot(&db).await == before,
                "unlinked LOGIN must preserve users, addresses, provider links and sessions"
            );
        }),
    )
    .await;
}

async fn assert_linked_login_preserves_addresses_and_links(
    provider_profiles: &[(Option<&str>, bool)],
) {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, Box::pin(async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("linked owner");
        let owner_email = fixtures::DbFixtures::user_email()
            .arthur_primary(owner.id())
            .commit(db.clone())
            .await
            .expect("owner email");
        let other = fixtures::DbFixtures::user().bob().commit(db.clone()).await.expect("other account");
        fixtures::DbFixtures::user_email().bob_primary(other.id()).commit(db.clone()).await.expect("other email");
        let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
            .expect("test authority configuration");
        SeaOrmIdentityRepository::new(db.clone())
            .ensure_platform_identity(owner.id(), &config.jwt.platform_issuer())
            .await
            .expect("canonical platform identity");
        let mut profile = fixtures::idp_connect::resources::github_arthur();
        fixtures::DbFixtures::provider_token().arthur_github(owner.id())
            .provider_user_id(profile.id.clone())
            .access_token("stored_provider_access_token")
            .commit(db.clone()).await.expect("exact linked external ID");
        let idp = IdpConnectFixtures::service().await;
        let client = browser_client();
        for &(email, verified) in provider_profiles {
            idp.reset().await;
            profile.email = email.map(str::to_owned);
            profile.email_verified = verified;
            let delivered = mock_delivered_authentication(
                &idp,
                fixtures::idp_connect::resources::success_tokens(),
                profile.clone(),
            )
            .await;
            let (state, cookie) = browser_flow::login(&client, &base, "github", &idp).await;
            let emails_before = email_rows_snapshot(&db).await;
            let links_before = provider_links_snapshot(&db).await;
            let result = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
            assert!(
                delivered.load(std::sync::atomic::Ordering::SeqCst),
                "LOGIN must reach the successful v2 completion responder"
            );
            assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
            assert_consumed_and_purged(&db, &state).await;
            assert_eq!(
                result.status(),
                200,
                "an exact linked identity must sign in regardless of provider email"
            );
            let result: Value = result.json().await.expect("LOGIN result");
            assert_eq!(result["operation"], "login");
            assert_eq!(result["user"]["id"], owner.id().to_string());
            assert!(
                email_rows_snapshot(&db).await == emails_before,
                "LOGIN must preserve saved addresses"
            );
            assert!(
                provider_links_snapshot(&db).await == links_before,
                "LOGIN must preserve provider links and stored provider tokens"
            );
            assert!(other.check(db.clone()).await.expect("other account unchanged"));
            assert_eq!(
                result["user"]["email"].as_str(),
                Some(owner_email.email()),
                "LOGIN must return the linked account's saved primary email"
            );

            let access = result["access_token"]
                .as_str()
                .filter(|token| !token.is_empty())
                .expect("LOGIN access token");
            let refresh = result["refresh_token"]
                .as_str()
                .filter(|token| !token.is_empty())
                .expect("LOGIN refresh token");
            let me = client
                .get(format!("{base}/api/me"))
                .bearer_auth(access)
                .send()
                .await
                .unwrap_or_else(|_| panic!("LOGIN access token could not be checked at /api/me"));
            assert_eq!(me.status(), 200, "LOGIN session must admit the linked account");
            let me: Value = me.json().await.expect("linked account profile");
            assert_eq!(me["id"], owner.id().to_string());

            let hash = iam_domain::entity::token::RefreshToken::hash_token(refresh);
            let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT COUNT(*) AS count FROM refresh_tokens WHERE user_id=$1 AND token=$2 AND is_valid AND expires_at>NOW()",
                [owner.id().into(), hash.into()])).await.expect("persisted LOGIN session").expect("count row");
            assert_eq!(row.try_get::<i64>("", "count").expect("valid refresh count"), 1);
            assert_denied_without_exchange(
                callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
                &idp,
                1,
            )
            .await;
        }
    })).await;
}

#[tokio::test]
#[serial]
async fn linked_legacy_github_requires_an_enrolled_local_authenticator() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = fixtures::DbFixtures::user()
                .arthur()
                .commit(db.clone())
                .await
                .expect("linked owner");
            let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
                .expect("test authority configuration");
            SeaOrmIdentityRepository::new(db.clone())
                .ensure_platform_identity(owner.id(), &config.jwt.platform_issuer())
                .await
                .expect("canonical platform identity");
            let profile = fixtures::idp_connect::resources::github_arthur();
            fixtures::DbFixtures::provider_token()
                .arthur_github(owner.id())
                .provider_user_id(profile.id.clone())
                .commit(db.clone())
                .await
                .expect("exact linked external ID");
            // Legacy login must require the factor even on a listener without its decryption key.
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO totp_credentials (user_id,enrollment_id,sealed_seed,expires_at,last_used_step)
                 VALUES ($1,$2,$3,now()+interval '10 minutes',0)",
                [owner.id().into(), uuid::Uuid::new_v4().into(), vec![0_u8; 48].into()],
            ))
            .await
            .expect("active authenticator fixture");
            let idp = IdpConnectFixtures::service().await;
            idp.reset().await;
            let delivered = mock_delivered_authentication(
                &idp,
                fixtures::idp_connect::resources::success_tokens(),
                profile,
            )
            .await;
            let client = browser_client();
            let before = business_snapshot(&db).await;
            let (state, cookie) = browser_flow::login(&client, &base, "github", &idp).await;
            let refused = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
            assert!(delivered.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(refused.status(), reqwest::StatusCode::FORBIDDEN);
            let body: Value = refused.json().await.expect("legacy OAuth error");
            assert_eq!(body["error"]["error_code"], "totp_required");
            assert!(body.get("access_token").is_none() && body.get("refresh_token").is_none());
            assert_consumed_and_purged(&db, &state).await;
            assert_snapshot_unchanged(&business_snapshot(&db).await, &before);
        }),
    )
    .await;
}

/// G7/G8: opaque subject IDs belong to the configured provider namespace;
/// replicas share the writer, not an in-memory identity mapping.
#[tokio::test]
#[serial]
async fn identical_opaque_ids_in_two_provider_instances_stay_distinct_and_replica_login_is_stable()
{
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let (replica, _) = Box::pin(common::setup_test_replica(&fixture))
                .await
                .expect("second IAM root");
            assert_ne!(
                base, replica,
                "identity stability must use distinct listeners"
            );
            let db = fixture.db();
            let arthur = fixtures::DbFixtures::user()
                .arthur()
                .commit(db.clone())
                .await
                .expect("Arthur");
            fixtures::DbFixtures::user_email()
                .arthur_primary(arthur.id())
                .commit(db.clone())
                .await
                .expect("Arthur email");
            let bob = fixtures::DbFixtures::user()
                .bob()
                .commit(db.clone())
                .await
                .expect("Bob");
            fixtures::DbFixtures::user_email()
                .bob_primary(bob.id())
                .commit(db.clone())
                .await
                .expect("Bob email");
            let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
                .expect("test authority configuration");
            let identities = SeaOrmIdentityRepository::new(db.clone());
            for user_id in [arthur.id(), bob.id()] {
                identities
                    .ensure_platform_identity(user_id, &config.jwt.platform_issuer())
                    .await
                    .expect("canonical identity");
            }
            fixtures::DbFixtures::provider_token()
                .arthur_github(arthur.id())
                .provider_user_id("00012345")
                .commit(db.clone())
                .await
                .expect("GitHub link");
            fixtures::DbFixtures::provider_token()
                .gitlab(bob.id())
                .provider_user_id("00012345")
                .commit(db.clone())
                .await
                .expect("GitLab link");
            let idp = IdpConnectFixtures::service().await;
            let mut github = fixtures::idp_connect::resources::github_arthur();
            github.id = "00012345".to_owned();
            let mut gitlab = fixtures::idp_connect::resources::gitlab_alice();
            gitlab.id = "00012345".to_owned();
            gitlab.email = Some("bob@example.com".to_owned());
            idp.mock_complete_success(
                "github",
                fixtures::idp_connect::resources::success_tokens(),
                github,
            )
            .await;
            idp.mock_complete_success(
                "gitlab",
                fixtures::idp_connect::resources::success_tokens(),
                gitlab,
            )
            .await;
            let client = browser_client();
            for (listener, provider, expected_user) in [
                (&base, "github", arthur.id()),
                (&base, "gitlab", bob.id()),
                (&replica, "github", arthur.id()),
            ] {
                let (state, cookie) = browser_flow::login(&client, listener, provider, &idp).await;
                let response = callback(
                    &client,
                    listener,
                    &format!("{provider}/callback"),
                    &state,
                    Some(&cookie),
                )
                .await;
                assert_eq!(response.status(), 200);
                let response: Value = response.json().await.expect("instance LOGIN result");
                assert_eq!(
                    response["user"]["id"],
                    expected_user.to_string(),
                    "provider namespace must retain its IAM UUID"
                );
                assert_consumed_and_purged(&db, &state).await;
            }
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT COUNT(*) FILTER (WHERE provider='github' AND user_id=$1) AS github,
                    COUNT(*) FILTER (WHERE provider='gitlab' AND user_id=$2) AS gitlab,
                    COUNT(*) AS total FROM provider_tokens WHERE provider_user_id='00012345'",
                    [arthur.id().into(), bob.id().into()],
                ))
                .await
                .expect("opaque instance links")
                .expect("count row");
            assert_eq!(row.try_get::<i64>("", "github").expect("GitHub link"), 1);
            assert_eq!(row.try_get::<i64>("", "gitlab").expect("GitLab link"), 1);
            assert_eq!(row.try_get::<i64>("", "total").expect("distinct links"), 2);
            assert_eq!(idp.endpoint_counts().await, [3, 3, 0, 0, 0]);
        }),
    )
    .await;
}

// T-1/G7: exact email snapshots catch reassignment, promotion and extra rows.
async fn email_rows_snapshot(db: &sea_orm::DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)::text AS snapshot FROM user_emails t".to_owned()))
        .await.expect("email snapshot").expect("snapshot row")
        .try_get("", "snapshot").expect("email snapshot JSON")
}

// Q1: do not print snapshots containing fixture credentials on failure.
async fn provider_links_snapshot(db: &sea_orm::DatabaseConnection) -> String {
    db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)::text AS snapshot FROM provider_tokens t".to_owned()))
        .await.expect("provider links snapshot").expect("snapshot row")
        .try_get("", "snapshot").expect("provider links snapshot JSON")
}

async fn mock_delivered_authentication(
    idp: &IdpConnectMockService,
    tokens: idp_connect_contract::dto::ProviderTokens,
    profile: idp_connect_contract::dto::ProviderUserProfile,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let delivered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let receipt = delivered.clone();
    let authentication = idp_connect_contract::dto::ProviderAuthentication { tokens, profile };
    // No default complete responder is mounted before this observer.
    idp.mock_complete_with("github", move |_| {
        receipt.store(true, std::sync::atomic::Ordering::SeqCst);
        wiremock::ResponseTemplate::new(200).set_body_json(&authentication)
    })
    .await;
    delivered
}

async fn seed_linked_arthur(db: std::sync::Arc<sea_orm::DatabaseConnection>) {
    let owner = fixtures::DbFixtures::user()
        .arthur()
        .commit(db.clone())
        .await
        .expect("linked owner");
    fixtures::DbFixtures::user_email()
        .arthur_primary(owner.id())
        .commit(db.clone())
        .await
        .expect("saved primary address");
    let profile = fixtures::idp_connect::resources::github_arthur();
    fixtures::DbFixtures::provider_token()
        .arthur_github(owner.id())
        .provider_user_id(profile.id)
        .commit(db.clone())
        .await
        .expect("exact provider link");
    let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
        .expect("test authority configuration");
    SeaOrmIdentityRepository::new(db)
        .ensure_platform_identity(owner.id(), &config.jwt.platform_issuer())
        .await
        .expect("canonical identity");
}

const SIGNUP_REDIRECT: &str = "http://127.0.0.1:8081/iam/api/auth/github/signup-callback";

async fn signup_start(
    client: &Client,
    base: &str,
    idp: &IdpConnectMockService,
) -> (String, String) {
    idp.mock_authorize_authentication("github").await;
    let response = client
        .get(format!("{base}/api/auth/github/signup"))
        .send()
        .await
        .expect("provider Signup START");
    assert_eq!(
        response.status(),
        303,
        "provider Signup START must be wired"
    );
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .expect("Signup browser cookie")
        .split(';')
        .next()
        .expect("Signup cookie pair")
        .to_owned();
    let redirect = Url::parse(
        response.headers()["location"]
            .to_str()
            .expect("Signup location"),
    )
    .expect("Signup authorize URL");
    let redirect_uri = redirect
        .query_pairs()
        .find(|(key, _)| key == "redirect_uri")
        .expect("provider redirect URI")
        .1;
    assert_eq!(redirect_uri, SIGNUP_REDIRECT);
    let state = redirect
        .query_pairs()
        .find(|(key, _)| key == "state")
        .expect("Signup state")
        .1
        .into_owned();
    (state, cookie)
}

async fn signup_callback(
    client: &Client,
    base: &str,
    idp: &IdpConnectMockService,
    profile: idp_connect_contract::dto::ProviderUserProfile,
) -> (Response, String, String) {
    let delivered = mock_delivered_authentication(
        idp,
        fixtures::idp_connect::resources::success_tokens(),
        profile,
    )
    .await;
    let (state, cookie) = signup_start(client, base, idp).await;
    assert_denied_without_exchange(
        callback(client, base, "github/callback", &state, Some(&cookie)).await,
        idp,
        0,
    )
    .await;
    let response = callback(
        client,
        base,
        "github/signup-callback",
        &state,
        Some(&cookie),
    )
    .await;
    assert!(
        delivered.load(std::sync::atomic::Ordering::SeqCst),
        "Signup callback must receive a successful v2 completion; IAM returned {}",
        response.status()
    );
    assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
    (response, cookie, state)
}

async fn signup_business_snapshot(db: &sea_orm::DatabaseConnection) -> (String, String) {
    let identities = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COALESCE(jsonb_agg(to_jsonb(i) ORDER BY i.id), '[]'::jsonb)::text AS snapshot \
             FROM identities i"
                .to_owned(),
        ))
        .await
        .expect("identity snapshot")
        .expect("identity snapshot row")
        .try_get("", "snapshot")
        .expect("identity snapshot JSON");
    (business_snapshot(db).await, identities)
}

async fn assert_consumed_without_signup_preparation(db: &sea_orm::DatabaseConnection, state: &str) {
    assert_consumed_and_purged(db, state).await;
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT preparation_digest IS NULL AND preparation_payload IS NULL AS absent
         FROM oauth_transactions WHERE state_hash=$1 AND operation='signup'",
            [hash.into()],
        ))
        .await
        .expect("read Signup transaction")
        .expect("consumed Signup row");
    assert!(
        row.try_get::<bool>("", "absent")
            .expect("preparation absence"),
        "guidance must not leave a Signup preparation"
    );
}

#[tokio::test]
#[serial]
async fn provider_login_cancellation_consumes_state_without_exchange_or_business_writes() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            seed_linked_arthur(db.clone()).await;
            let idp = IdpConnectFixtures::service().await;
            idp.mock_github_happy_arthur().await;
            let client = browser_client();
            let (state, cookie) = browser_flow::login(&client, &base, "github", &idp).await;
            let before = signup_business_snapshot(&db).await;
            let cancelled = client
                .get(format!("{base}/api/auth/github/callback"))
                .query(&[("error", "access_denied"), ("state", state.as_str())])
                .header(reqwest::header::COOKIE, &cookie)
                .send()
                .await
                .unwrap_or_else(|_| {
                    panic!("cancellation callback transport failed (URL redacted)")
                });
            assert_signup_error(
                cancelled,
                400,
                "oauth_provider_error",
                "OAuth provider rejected the request",
            )
            .await;
            assert_eq!(idp.endpoint_counts().await, [1, 0, 0, 0, 0]);
            assert_consumed_and_purged(&db, &state).await;
            assert_denied_without_exchange(
                callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
                &idp,
                0,
            )
            .await;
            assert!(
                signup_business_snapshot(&db).await == before,
                "cancellation must not write account state"
            );
        }),
    )
    .await;
}

#[tokio::test]
#[serial]
async fn provider_signup_guidance_preserves_existing_accounts() {
    let (fixture, base, _, events) = Box::pin(common::setup_test_server_with_mock_events())
        .await
        .expect("IAM harness with event capture");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("account");
            let primary = fixtures::DbFixtures::user_email().arthur_primary(owner.id())
                .commit(db.clone()).await.expect("verified primary");
            let secondary = fixtures::DbFixtures::user_email().arthur_secondary(owner.id())
                .commit(db.clone()).await.expect("unverified secondary");
            let linked = fixtures::idp_connect::resources::github_arthur();
            fixtures::DbFixtures::provider_token().arthur_github(owner.id())
                .provider_user_id(linked.id.clone())
                .commit(db.clone()).await.expect("exact provider link");

            let idp = IdpConnectFixtures::service().await;
            let client = browser_client();
            let before = signup_business_snapshot(&db).await;
            let owner_id = owner.id().to_string();
            for (subject, email, proof, expected) in [
                (linked.id.as_str(), None, false, "provider_sign_in_required"),
                (linked.id.as_str(), Some(secondary.email()), true, "provider_sign_in_required"),
                ("unlinked-signup-subject", Some(primary.email()), true, "existing_account"),
                ("unlinked-signup-subject", Some(secondary.email()), false, "existing_account"),
            ] {
                idp.reset().await;
                let mut profile = linked.clone();
                profile.id = subject.to_owned();
                profile.email = email.map(str::to_owned);
                profile.email_verified = proof;
                let (response, _, state) = signup_callback(&client, &base, &idp, profile).await;
                assert_eq!(response.status(), 409);
                let body: Value = response.json().await.expect("Signup guidance JSON");
                assert_eq!(body["error"]["error_code"].as_str(), Some(expected));
                let message = body["error"]["message"].as_str().expect("guidance message");
                assert!(
                    body == json!({"error": {"status": 409, "error_code": expected, "message": message}}),
                    "Signup guidance must only return the generic error envelope"
                );
                for account_detail in [owner_id.as_str(), "arthur", primary.email(), secondary.email()] {
                    assert!(!message.contains(account_detail), "Signup guidance must not expose account details");
                }
                assert!(signup_business_snapshot(&db).await == before, "Signup guidance must not write account state");
                assert_consumed_without_signup_preparation(&db, &state).await;
                assert_eq!(events.get_event_count(), 0, "Signup guidance must not publish a notification");
            }
        }),
    )
    .await;
}

#[tokio::test]
#[serial]
async fn provider_signup_confirmation_issues_first_session_for_proved_email() {
    assert_signup_confirmation_issues_first_session(true, false).await;
}

#[tokio::test]
#[serial]
async fn provider_signup_confirmation_issues_first_session_for_unproved_email() {
    assert_signup_confirmation_issues_first_session(false, false).await;
}

#[tokio::test]
#[serial]
async fn provider_signup_rolls_back_late_failure_and_allows_one_confirmation_winner() {
    assert_signup_confirmation_issues_first_session(false, true).await;
}

async fn confirm_signup(
    client: &Client,
    base: &str,
    preparation: &str,
    username: &str,
    cookie: Option<&str>,
) -> Response {
    let mut request = client
        .post(format!("{base}/api/auth/provider-signup/confirm"))
        .json(&json!({"preparation_token": preparation, "username": username}));
    if let Some(cookie) = cookie {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    request.send().await.expect("provider Signup confirmation")
}

async fn assert_signup_error(response: Response, status: u16, code: &str, message: &str) {
    assert_eq!(response.status(), status);
    let body: Value = response.json().await.expect("OAuth refusal JSON");
    assert!(
        body == json!({"error": {"status": status, "error_code": code, "message": message}}),
        "the refusal must return only the fixed {code} envelope"
    );
}

async fn signup_preparation(response: Response) -> String {
    assert_eq!(response.status(), 202, "eligible Signup must be prepared");
    let body: Value = response.json().await.expect("Signup preparation JSON");
    assert_eq!(body["operation"], "signup_prepared");
    body["preparation_token"]
        .as_str()
        .filter(|handle| !handle.is_empty())
        .expect("Signup preparation handle")
        .to_owned()
}

#[tokio::test]
#[serial]
async fn provider_signup_refuses_invalid_claimed_and_expired_confirmation() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            fixtures::DbFixtures::user()
                .arthur()
                .commit(db.clone())
                .await
                .expect("claimed username");
            let idp = IdpConnectFixtures::service().await;
            let client = browser_client();
            let profile = fixtures::idp_connect::resources::github_arthur();
            let before = signup_business_snapshot(&db).await;
            let (response, cookie, state) = signup_callback(&client, &base, &idp, profile).await;
            let handle = signup_preparation(response).await;
            for (username, status, code, message) in [
                ("!", 422, "invalid_username", "Invalid username"),
                (
                    "arthur",
                    409,
                    "signup_conflict",
                    "Signup could not be completed",
                ),
            ] {
                let refused =
                    confirm_signup(&client, &base, &handle, username, Some(&cookie)).await;
                assert_signup_error(refused, status, code, message).await;
                assert!(
                    signup_business_snapshot(&db).await == before,
                    "{code} must not write account state"
                );
            }

            let hash =
                iam_domain::entity::oauth_transaction::hash_oauth_bytes(state.as_bytes()).to_vec();
            let expired = db
                .execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "UPDATE oauth_transactions SET expires_at=clock_timestamp()-INTERVAL '1 second'
             WHERE state_hash=$1 AND operation='signup' AND consumed_at IS NOT NULL
               AND preparation_digest IS NOT NULL AND preparation_payload IS NOT NULL",
                    [hash.clone().into()],
                ))
                .await
                .expect("expire just the prepared transaction");
            assert_eq!(expired.rows_affected(), 1);
            let refused =
                confirm_signup(&client, &base, &handle, "validusername", Some(&cookie)).await;
            assert_signup_error(
                refused,
                400,
                "invalid_preparation",
                "Invalid signup preparation",
            )
            .await;
            let retained = db.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 FROM oauth_transactions WHERE state_hash=$1 AND preparation_digest IS NOT NULL
             AND preparation_payload IS NOT NULL AND expires_at<=clock_timestamp()",
            [hash.into()],
        )).await.expect("read the unpurged expired preparation");
            assert!(
                retained.is_some(),
                "expiry must be enforced even before cleanup"
            );
            assert!(
                signup_business_snapshot(&db).await == before,
                "expiry must not write account state"
            );
            assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        }),
    )
    .await;
}

#[tokio::test]
#[serial]
async fn provider_signup_distinct_preparations_compete_for_one_username() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let idp = IdpConnectFixtures::service().await;
            let client = browser_client();
            let first = fixtures::idp_connect::resources::github_arthur();
            let second = fixtures::idp_connect::resources::github_bob();
            let before = signup_business_snapshot(&db).await;
            let (response, first_cookie, first_state) =
                signup_callback(&client, &base, &idp, first.clone()).await;
            let first_handle = signup_preparation(response).await;
            idp.reset().await;
            let (response, second_cookie, second_state) =
                signup_callback(&client, &base, &idp, second.clone()).await;
            let second_handle = signup_preparation(response).await;
            assert!(
                first_state != second_state
                    && first_cookie != second_cookie
                    && first_handle != second_handle,
                "the race must use two independent browser preparations"
            );
            assert!(
                first.id != second.id && first.email != second.email,
                "only the username must collide"
            );
            assert!(
                signup_business_snapshot(&db).await == before,
                "preparing both contenders must not write account state"
            );
            let username = "sharedprovidername";
            let (first_result, second_result) = tokio::join!(
                confirm_signup(&client, &base, &first_handle, username, Some(&first_cookie)),
                confirm_signup(
                    &client,
                    &base,
                    &second_handle,
                    username,
                    Some(&second_cookie)
                ),
            );
            let (winner, profile, loser) = if first_result.status() == 200 {
                (first_result, first, second_result)
            } else {
                (second_result, second, first_result)
            };
            assert_signup_error(
                loser,
                409,
                "signup_conflict",
                "Signup could not be completed",
            )
            .await;
            assert_eq!(winner.status(), 200);
            let body: Value = winner.json().await.expect("winner session JSON");
            let id = body["user"]["id"]
                .as_str()
                .expect("winner account ID")
                .parse()
                .expect("winner UUID");
            let refresh = body["refresh_token"]
                .as_str()
                .filter(|value| !value.is_empty())
                .expect("winner refresh");
            assert!(body["access_token"]
                .as_str()
                .is_some_and(|value| !value.is_empty()));
            let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
                .expect("test authority configuration");
            assert_signup_rows(
                &db,
                id,
                username,
                &profile,
                &config.jwt.platform_issuer(),
                refresh,
            )
            .await;
            assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        }),
    )
    .await;
}

async fn assert_signup_confirmation_refused(response: Response) {
    assert_eq!(
        response.status(),
        400,
        "invalid preparation must be refused"
    );
    let body: Value = response.json().await.expect("confirmation refusal JSON");
    for field in ["user", "access_token", "refresh_token", "preparation_token"] {
        assert!(body.get(field).is_none(), "refusal must not return {field}");
    }
}

async fn assert_signup_confirmation_issues_first_session(
    proof: bool,
    exercise_writer_failure: bool,
) {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(
        &fixture,
        Box::pin(async {
            let db = fixture.db();
            let idp = IdpConnectFixtures::service().await;
            let client = browser_client();
            let mut profile = fixtures::idp_connect::resources::github_arthur();
            profile.email_verified = proof;
            let email = profile.email.as_deref().expect("fixture supplied email");
            let username = "confirmedprovider";
            let before = signup_business_snapshot(&db).await;

            let (response, cookie, _) =
                signup_callback(&client, &base, &idp, profile.clone()).await;
            let preparation = assert_signup_preparation_requires_browser_binding(
                response, &db, &client, &base, username, &before,
            )
            .await;

            let response = if exercise_writer_failure {
                confirm_signup_after_writer_failure_and_race(
                    &db,
                    &client,
                    &base,
                    &preparation,
                    username,
                    &cookie,
                    &before,
                )
                .await
            } else {
                confirm_signup(&client, &base, &preparation, username, Some(&cookie)).await
            };
            assert_eq!(
                response.status(),
                200,
                "bound Signup confirmation must open the first session"
            );
            let completed: Value = response.json().await.expect("confirmed Signup JSON");
            let user_id: uuid::Uuid = completed["user"]["id"]
                .as_str()
                .expect("account ID")
                .parse()
                .expect("account UUID");
            assert_eq!(completed["user"]["email"].as_str(), Some(email));
            assert_eq!(completed["user"]["username"], username);
            assert!(completed["expires_in"]
                .as_u64()
                .is_some_and(|seconds| seconds > 0));
            let access = completed["access_token"]
                .as_str()
                .filter(|value| !value.is_empty())
                .expect("first access token");
            let refresh = completed["refresh_token"]
                .as_str()
                .filter(|value| !value.is_empty())
                .expect("first refresh token");
            let config = iam_configuration::load_config_fresh::<iam_configuration::AppConfig>()
                .expect("test authority configuration");
            let issuer = config.jwt.platform_issuer();
            assert_signup_rows(&db, user_id, username, &profile, &issuer, refresh).await;

            let me = client
                .get(format!("{base}/api/me"))
                .bearer_auth(access)
                .send()
                .await
                .expect("confirmed session at /api/me");
            assert_eq!(me.status(), 200);
            let me: Value = me.json().await.expect("confirmed account profile");
            assert_eq!(me["id"], user_id.to_string());

            let committed = signup_business_snapshot(&db).await;
            assert_signup_confirmation_refused(
                confirm_signup(&client, &base, &preparation, username, Some(&cookie)).await,
            )
            .await;
            assert!(
                signup_business_snapshot(&db).await == committed,
                "replay must not create a second session"
            );
            assert_eq!(
                idp.endpoint_counts().await,
                [1, 1, 0, 0, 0],
                "confirmation must not call the provider again"
            );
            let renewal = client
                .post(format!("{base}/api/token/refresh"))
                .json(&json!({"refresh_token": refresh}))
                .send()
                .await
                .expect("renew first session");
            assert_eq!(renewal.status(), 200);
        }),
    )
    .await;
}

async fn assert_signup_preparation_requires_browser_binding(
    response: Response,
    db: &sea_orm::DatabaseConnection,
    client: &Client,
    base: &str,
    username: &str,
    before: &(String, String),
) -> String {
    assert_eq!(
        response.status(),
        202,
        "available email must yield preparation"
    );
    let prepared: Value = response.json().await.expect("Signup preparation JSON");
    assert_eq!(prepared["operation"], "signup_prepared");
    let preparation = prepared["preparation_token"]
        .as_str()
        .filter(|value| !value.is_empty())
        .expect("opaque Signup preparation");
    for field in [
        "user",
        "user_id",
        "access_token",
        "refresh_token",
        "registration_token",
        "suggested_username",
    ] {
        assert!(
            prepared.get(field).is_none(),
            "preparation must not return {field}"
        );
    }
    assert!(
        signup_business_snapshot(db).await == *before,
        "preparation must not create business rows"
    );
    assert_signup_confirmation_refused(
        confirm_signup(client, base, preparation, username, None).await,
    )
    .await;
    assert!(
        signup_business_snapshot(db).await == *before,
        "missing browser binding must not create business rows"
    );
    preparation.to_owned()
}

async fn confirm_signup_after_writer_failure_and_race(
    db: &sea_orm::DatabaseConnection,
    client: &Client,
    base: &str,
    preparation: &str,
    username: &str,
    cookie: &str,
    before: &(String, String),
) -> Response {
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "ALTER TABLE refresh_tokens ADD CONSTRAINT provider_signup_test_refuse_session CHECK (false) NOT VALID".to_owned(),
    )).await.expect("install late writer failure");
    let failed = confirm_signup(client, base, preparation, username, Some(cookie)).await;
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "ALTER TABLE refresh_tokens DROP CONSTRAINT provider_signup_test_refuse_session".to_owned(),
    ))
    .await
    .expect("remove late writer failure");
    assert_eq!(failed.status(), 503);
    let body: Value = failed.json().await.expect("writer failure JSON");
    assert!(body.get("access_token").is_none() && body.get("refresh_token").is_none());
    assert!(
        signup_business_snapshot(db).await == *before,
        "late refresh insert failure must roll back every business row"
    );

    let (first, second) = tokio::join!(
        confirm_signup(client, base, preparation, username, Some(cookie)),
        confirm_signup(client, base, preparation, username, Some(cookie)),
    );
    let (winner, loser) = if first.status() == 200 {
        (first, second)
    } else {
        (second, first)
    };
    assert_signup_confirmation_refused(loser).await;
    winner
}

async fn assert_signup_rows(
    db: &sea_orm::DatabaseConnection,
    user_id: uuid::Uuid,
    username: &str,
    profile: &idp_connect_contract::dto::ProviderUserProfile,
    issuer: &str,
    refresh: &str,
) {
    let refresh_hash = iam_domain::entity::token::RefreshToken::hash_token(refresh);
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT
              (SELECT count(*) = 1 AND count(*) FILTER (WHERE id=$1::uuid AND username=$2) = 1
               FROM users) AS account,
              (SELECT count(*) = 1 AND count(*) FILTER
                (WHERE user_id=$1 AND email=$3 AND is_primary AND is_verified=$4) = 1
               FROM user_emails) AS primary_email,
              (SELECT count(*) = 1 AND count(*) FILTER
                (WHERE user_id=$1 AND provider='github' AND provider_user_id=$5) = 1
               FROM provider_tokens) AS provider_link,
              (SELECT count(*) = 1 AND count(*) FILTER
                (WHERE user_id=$1 AND issuer=$6 AND subject=$1::uuid::text AND kind='platform') = 1
               FROM identities) AS platform_identity,
              (SELECT count(*) = 1 AND count(*) FILTER
                (WHERE user_id=$1 AND token=$7 AND is_valid AND expires_at>NOW()) = 1
               FROM refresh_tokens) AS first_session",
            [
                user_id.into(),
                username.into(),
                profile
                    .email
                    .as_deref()
                    .expect("fixture supplied email")
                    .into(),
                profile.email_verified.into(),
                profile.id.as_str().into(),
                issuer.into(),
                refresh_hash.into(),
            ],
        ))
        .await
        .expect("read Signup writer state")
        .expect("Signup writer state row");
    for effect in [
        "account",
        "primary_email",
        "provider_link",
        "platform_identity",
        "first_session",
    ] {
        assert!(
            row.try_get::<bool>("", effect)
                .expect("Signup writer effect"),
            "exactly one matching {effect} must be committed"
        );
    }
}

fn assert_explicit_link_error(
    status: reqwest::StatusCode,
    body: &Value,
    error_code: &str,
    message: &str,
) {
    assert_eq!(status, 409, "explicit LINK conflict must return HTTP 409");
    assert_eq!(body["error"]["status"], 409, "nested conflict status");
    assert_eq!(
        body["error"]["error_code"], error_code,
        "specific LINK conflict code"
    );
    // Exact envelope forbids extra account/identity/token fields as well as
    // addresses, raw domain errors or credentials embedded in the message.
    assert!(
        body == &json!({"error": {
            "status": 409,
            "error_code": error_code,
            "message": message,
        }}),
        "explicit LINK must return only the agreed nested error and fixed safe message"
    );
}

// STORY-005.01: compare complete persisted rows without printing credentials or
// account identities on failure. The existing snapshot includes password hashes,
// every email flag, provider credentials and refresh sessions for both accounts.
async fn assert_explicit_link_conflict(
    profile: idp_connect_contract::dto::ProviderUserProfile,
    error_code: &str,
    message: &str,
) {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user()
            .arthur()
            .commit(db.clone())
            .await
            .expect("explicit LINK target");
        fixtures::DbFixtures::user_email()
            .arthur_primary(owner.id())
            .commit(db.clone())
            .await
            .expect("target primary email");
        fixtures::DbFixtures::user_email()
            .arthur_secondary(owner.id())
            .commit(db.clone())
            .await
            .expect("target unverified secondary email");
        let other = fixtures::DbFixtures::user()
            .bob()
            .commit(db.clone())
            .await
            .expect("other account");
        fixtures::DbFixtures::user_email()
            .bob_primary(other.id())
            .commit(db.clone())
            .await
            .expect("other primary email");
        fixtures::DbFixtures::user_email()
            .secondary_unverified(other.id())
            .email("bob-secondary@example.com")
            .commit(db.clone())
            .await
            .expect("other unverified secondary email");
        fixtures::DbFixtures::provider_token()
            .gitlab(owner.id())
            .provider_user_id("12345")
            .access_token("old_gitlab_token_123")
            .commit(db.clone())
            .await
            .expect("target existing sign-in method");
        fixtures::DbFixtures::provider_token()
            .arthur_github(other.id())
            .provider_user_id("67890")
            .access_token("other_github_token_678")
            .commit(db.clone())
            .await
            .expect("other existing sign-in method");
        let idp = IdpConnectFixtures::service().await;
        let delivered = mock_delivered_authentication(
            &idp,
            fixtures::idp_connect::resources::success_tokens(),
            profile,
        )
        .await;
        let client = browser_client();
        // The target is authenticated at real BEGIN; callback uses its bound cookie.
        let (state, cookie) =
            browser_flow::link(&client, &base, "github", owner.id(), &idp).await;
        let before = business_snapshot(&db).await;
        let response = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
        let status = response.status();
        let body: Value = response.json().await.expect("explicit LINK refusal JSON");
        assert!(
            delivered.load(std::sync::atomic::Ordering::SeqCst),
            "explicit LINK must reach valid provider complete before business refusal"
        );
        assert!(
            business_snapshot(&db).await == before,
            "explicit LINK refusal must preserve both accounts, all address fields and persisted sign-in methods"
        );
        assert_consumed_and_purged(&db, &state).await;
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        assert_denied_without_exchange(
            callback(&client, &base, "github/callback", &state, Some(&cookie)).await,
            &idp,
            1,
        )
        .await;
        assert!(
            business_snapshot(&db).await == before,
            "replayed explicit LINK refusal must preserve all persisted account state"
        );
        assert_consumed_and_purged(&db, &state).await;
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        assert_explicit_link_error(status, &body, error_code, message);
    })
    .await;
}

/// STORY-005.01/E4: an unlinked provider identity supplies another account's
/// address, even marked verified. Refuse as email conflict, never identity conflict.
#[tokio::test]
#[serial]
async fn explicit_link_with_another_accounts_email_returns_safe_email_conflict() {
    let mut profile = fixtures::idp_connect::resources::github_arthur();
    profile.id = "unlinked-provider-identity".to_owned();
    profile.email = Some("bob@example.com".to_owned());
    profile.email_verified = true;
    assert_explicit_link_conflict(
        profile,
        "provider_email_conflict",
        "Provider email address cannot be used",
    )
    .await;
}

/// STORY-005.01/E5: the provider identity belongs to the other account. No email
/// is supplied, isolating identity ownership from the email refusal policy.
#[tokio::test]
#[serial]
async fn explicit_link_with_another_accounts_identity_returns_safe_identity_conflict() {
    let mut profile = fixtures::idp_connect::resources::github_arthur();
    profile.id = "67890".to_owned();
    profile.email = None;
    assert_explicit_link_conflict(
        profile,
        "provider_already_linked",
        "This github account is already linked to another user",
    )
    .await;
}

/// T-1/G7: RELINK ignores an email already owned elsewhere, without borrowing
/// LINK's refusal policy or transferring/verifying that email.
#[tokio::test]
#[serial]
async fn relink_with_another_users_primary_email_replaces_tokens_without_reassigning_email() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("relink owner");
        fixtures::DbFixtures::user_email().arthur_primary(owner.id()).commit(db.clone()).await.expect("owner primary email");
        let other = fixtures::DbFixtures::user().bob().commit(db.clone()).await.expect("other email owner");
        fixtures::DbFixtures::user_email().bob_primary(other.id()).commit(db.clone()).await.expect("other primary email");
        fixtures::DbFixtures::provider_token().arthur_github(owner.id()).provider_user_id("12345")
            .access_token("old_github_token_123").commit(db.clone()).await.expect("existing relink tokens");
        let before_emails = email_rows_snapshot(&db).await;
        let idp = IdpConnectFixtures::service().await;
        let mut profile = fixtures::idp_connect::resources::github_arthur();
        profile.email = Some("bob@example.com".to_owned());
        profile.email_verified = true;
        let mut tokens = fixtures::idp_connect::resources::success_tokens();
        tokens.refresh_token = Some("new_github_refresh_token_123".to_owned());
        let delivered = mock_delivered_authentication(&idp, tokens.clone(), profile).await;
        let client = browser_client();
        let (state, cookie) = browser_flow::relink(&client, &base, "github", owner.id(), &idp).await;
        let response = callback(&client, &base, "github/relink-callback", &state, Some(&cookie)).await;
        assert!(delivered.load(std::sync::atomic::Ordering::SeqCst), "valid complete must reach RELINK");
        assert_eq!(response.status(), 200, "foreign email must not turn RELINK into LINK's refusal policy");
        let response: Value = response.json().await.expect("RELINK response");
        assert_eq!(response["user"]["id"], owner.id().to_string());
        assert_eq!(response["new_email_added"], false);
        assert!(email_rows_snapshot(&db).await == before_emails, "RELINK must not reassign, verify or add the other user's email");
        let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM provider_tokens WHERE user_id=$1 AND provider='github' AND provider_user_id='12345' AND access_token=$2 AND refresh_token=$3 AND expires_in=3600",
            [owner.id().into(), tokens.access_token.into(), tokens.refresh_token.into()]))
            .await.expect("replaced relink tokens").expect("count row");
        assert_eq!(row.try_get::<i64>("", "count").expect("replacement count"), 1, "RELINK must replace tokens on the original target");
        assert_consumed_and_purged(&db, &state).await;
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
    }).await;
}

async fn assert_link_imports_secondary_email_with_verification(proof: Option<bool>) {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user().arthur().commit(db.clone()).await.expect("link target");
        let primary = fixtures::DbFixtures::user_email().arthur_primary(owner.id()).commit(db.clone()).await.expect("existing primary email");
        let existing_method = fixtures::DbFixtures::provider_token()
            .gitlab(owner.id())
            .commit(db.clone())
            .await
            .expect("existing sign-in method");
        let idp = IdpConnectFixtures::service().await;
        let mut profile = fixtures::idp_connect::resources::github_arthur();
        profile.email = Some("provider-new@example.com".to_owned());
        profile.email_verified = proof.unwrap_or(false);
        let mut authentication = json!({
            "tokens": fixtures::idp_connect::resources::success_tokens(),
            "profile": profile,
        });
        if proof.is_none() {
            authentication["profile"]
                .as_object_mut()
                .expect("wire profile object")
                .remove("email_verified");
        }
        idp.mock_complete_with("github", move |_| {
            wiremock::ResponseTemplate::new(200).set_body_json(&authentication)
        }).await;
        let absent = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM user_emails WHERE email='provider-new@example.com'".to_owned()))
            .await.expect("new email precondition").expect("count row");
        assert_eq!(absent.try_get::<i64>("", "count").expect("absent email"), 0);
        let client = browser_client();
        let (state, cookie) = browser_flow::link(&client, &base, "github", owner.id(), &idp).await;
        let response = callback(&client, &base, "github/callback", &state, Some(&cookie)).await;
        assert_eq!(response.status(), 200);
        let response: Value = response.json().await.expect("LINK response");
        assert_eq!(response["user"]["id"], owner.id().to_string());
        assert_eq!(response["new_email_added"], true);
        let row = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT user_id,is_primary,is_verified FROM user_emails WHERE email='provider-new@example.com'".to_owned()))
            .await.expect("added provider email").expect("new email row");
        assert_eq!(row.try_get::<uuid::Uuid>("", "user_id").expect("email target"), owner.id());
        assert!(!row.try_get::<bool>("", "is_primary").expect("primary flag"), "LINK must import the address as secondary");
        assert!(primary.check(db.clone()).await.expect("primary email unchanged"));
        assert!(existing_method.check(db.clone()).await.expect("existing sign-in method unchanged"));
        assert_consumed_and_purged(&db, &state).await;
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        assert_eq!(
            row.try_get::<bool>("", "is_verified").expect("verification flag"),
            proof.unwrap_or(false),
            "LINK must preserve only an affirmative verification assertion for the imported address"
        );
        let imported = response["emails"]
            .as_array()
            .expect("LINK email list")
            .iter()
            .find(|email| email["email"] == "provider-new@example.com")
            .expect("imported address in LINK response");
        assert_eq!(imported["is_primary"], false);
        assert_eq!(imported["is_verified"], proof.unwrap_or(false));
    }).await;
}

#[tokio::test]
#[serial]
async fn explicit_link_imports_attested_email_as_verified() {
    Box::pin(assert_link_imports_secondary_email_with_verification(Some(
        true,
    )))
    .await;
}

#[tokio::test]
#[serial]
async fn explicit_link_imports_email_with_false_proof_as_unverified() {
    Box::pin(assert_link_imports_secondary_email_with_verification(Some(
        false,
    )))
    .await;
}

#[tokio::test]
#[serial]
async fn explicit_link_imports_email_without_proof_as_unverified() {
    Box::pin(assert_link_imports_secondary_email_with_verification(None)).await;
}

/// Q1/G7: characterize the existing `unique(provider,provider_user_id)` boundary,
/// not a new RELINK conflict guard. No email keeps LINK/RELINK email policy out.
#[tokio::test]
#[serial]
async fn relink_to_another_users_external_identity_refuses_without_replacing_either_link() {
    let (fixture, base, _) = Box::pin(setup_test_server()).await.expect("IAM harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let owner = fixtures::DbFixtures::user()
            .arthur()
            .commit(db.clone())
            .await
            .expect("relink owner");
        fixtures::DbFixtures::user_email()
            .arthur_primary(owner.id())
            .commit(db.clone())
            .await
            .expect("owner primary email");
        let other = fixtures::DbFixtures::user()
            .bob()
            .commit(db.clone())
            .await
            .expect("other link owner");
        fixtures::DbFixtures::user_email()
            .bob_primary(other.id())
            .commit(db.clone())
            .await
            .expect("other primary email");
        fixtures::DbFixtures::provider_token()
            .arthur_github(owner.id())
            .provider_user_id("12345")
            .access_token("old_github_token_123")
            .commit(db.clone())
            .await
            .expect("owner link");
        fixtures::DbFixtures::provider_token()
            .arthur_github(other.id())
            .provider_user_id("67890")
            .access_token("other_github_token_678")
            .commit(db.clone())
            .await
            .expect("distinct other link");
        let idp = IdpConnectFixtures::service().await;
        let mut profile = fixtures::idp_connect::resources::github_arthur();
        profile.id = "67890".to_owned();
        profile.email = None;
        let delivered = mock_delivered_authentication(
            &idp,
            fixtures::idp_connect::resources::success_tokens(),
            profile,
        )
        .await;
        let client = browser_client();
        let (state, cookie) =
            browser_flow::relink(&client, &base, "github", owner.id(), &idp).await;
        let before_links = provider_links_snapshot(&db).await;
        let before_emails = email_rows_snapshot(&db).await;
        let response = callback(
            &client,
            &base,
            "github/relink-callback",
            &state,
            Some(&cookie),
        )
        .await;
        assert!(
            delivered.load(std::sync::atomic::Ordering::SeqCst),
            "collision must be tested after valid complete, not a fixture failure"
        );
        assert!(
            response.status().is_client_error() || response.status().is_server_error(),
            "existing identity uniqueness must refuse the collision"
        );
        let body: Value = response.json().await.expect("generic collision refusal");
        for credential in [
            "access_token",
            "refresh_token",
            "registration_token",
            "user",
        ] {
            assert!(
                body.get(credential).is_none(),
                "collision refusal must not expose {credential}"
            );
        }
        assert!(
            provider_links_snapshot(&db).await == before_links,
            "collision must preserve both original links and every token field"
        );
        assert!(
            email_rows_snapshot(&db).await == before_emails,
            "no-email collision must preserve email ownership"
        );
        assert_consumed_and_purged(&db, &state).await;
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
        assert_denied_without_exchange(
            callback(
                &client,
                &base,
                "github/relink-callback",
                &state,
                Some(&cookie),
            )
            .await,
            &idp,
            1,
        )
        .await;
        assert!(
            provider_links_snapshot(&db).await == before_links,
            "replay must preserve both links and tokens"
        );
        assert_eq!(idp.endpoint_counts().await, [1, 1, 0, 0, 0]);
    })
    .await;
}
