//! Composed IAM Link routes with an isolated connector and real writer/replay stores.
use super::{
    assert_committed_link, link_authentication, seed_session_for_issuer, snapshot, LogicalPostgres,
    Session, Witness, ORIGIN, SECONDARY, SECRET, SUBJECT,
};
use crate::{common, fixtures::idp_connect::IdpConnectFixtures};
use anyhow::{ensure, Context as _};
use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_application::command::work_connection::administration::WorkAdministration;
use iam_configuration::{BrowserSessionConfig, SessionFallbackConfig};
use iam_domain::port::browser_session::BrowserOperation;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::{json, Value};
use std::{net::SocketAddr, sync::Arc};
use tower::ServiceExt as _;
use uuid::Uuid;

const SESSION: &str = "__Host-oodhive_session";
const OAUTH: &str = "__Host-iam-oauth-browser";

#[path = "browser_work_http.rs"]
mod work;

async fn app(
    pg: &LogicalPostgres,
    witness: &Witness,
    replay_password: &str,
    connector: &str,
    signup: bool,
) -> anyhow::Result<(Router, WorkAdministration, Uuid, Uuid)> {
    let mut config = common::writer_config(&pg.writer_url(), None)?;
    config.jwt.public_base_url = ORIGIN.into();
    config.jwt.issuer = config.jwt.platform_issuer();
    config.jwt.jwks_url = Some(format!("{ORIGIN}/iam/.well-known/jwks.json"));
    config.auth.jwt.platform_issuer = Some(config.jwt.issuer.clone());
    config.auth.jwt.jwks_url.clone_from(&config.jwt.jwks_url);
    config.auth.mesh.trusted_gateway_san = "envoy-mesh".into();
    config.session_checkpoint_token_env = None;
    config.browser = serde_json::from_value::<BrowserSessionConfig>(json!({
        "link": { "enabled": true, "maximum_auth_age_seconds": 600 },
        "replicated_account": true,
        "challenge_key": URL_SAFE_NO_PAD.encode(SECRET),
        "challenge_generation": witness.generation,
        "replay_dsn": pg.replay_dsn(replay_password)?,
    }))?;
    let github = config
        .idp
        .connectors
        .iter_mut()
        .find(|entry| entry.id == "github")
        .context("Link fixture requires the GitHub connector")?;
    github.base_url = format!("{connector}/oauth-connect/github");
    for redirect in &mut github.redirect_uris {
        *redirect = format!("{ORIGIN}{}", url::Url::parse(redirect)?.path());
    }
    let (organization, connection) = super::work::register(&mut config, "orion");
    if signup {
        config
            .idp
            .connectors
            .iter_mut()
            .find(|entry| entry.id == "orion")
            .context("missing work connector")?
            .redirect_uris
            .push(format!("{ORIGIN}/iam/api/auth/orion/signup-callback"));
    }
    let port = url::Url::parse(connector)?
        .port()
        .context("missing fixture port")?;

    let token_env = format!("IAM_LINK_FALLBACK_{}", Uuid::new_v4().simple());
    config.session_fallback = Some(SessionFallbackConfig {
        token_env: Some(token_env.clone()),
        max_connections: 1,
        concurrency: 1,
        spacing_ms: 1,
        response_ms: 580,
        response_margin_ms: 25,
        checkout_ms: 100,
        statement_ms: 180,
        cleanup_ms: 80,
    });
    let _keys = common::create_fixture_pem_files(&mut config)?;
    std::env::set_var(&token_env, Uuid::new_v4().simple().to_string());
    let app = Box::pin(iam_setup::app::build_with_fixture_idp(
        config,
        common::mock_publisher(Arc::new(common::MockEventPublisher::new())),
        "orion",
        port,
    ))
    .await;
    std::env::remove_var(&token_env);
    let app = app.map_err(|_| anyhow::anyhow!("could not build Link fixture IAM app"))?;
    let router = iam_http_server::browser_session::for_tls_listener(
        Router::new().nest("/iam", app.router()),
    );
    Ok((router, app.work_administration(), organization, connection))
}

struct LinkBrowser<'a> {
    router: Router,
    witness: &'a Witness,
    session: Session,
    oauth_cookie: Option<String>,
}

impl LinkBrowser<'_> {
    async fn operation(&self, action: BrowserOperation) -> anyhow::Result<Response> {
        self.post(action, json!({})).await
    }

    async fn post(&self, action: BrowserOperation, body: Value) -> anyhow::Result<Response> {
        let path = format!("/iam/api/browser/{}", action.route());
        let payload = body.to_string();
        let proof = self.witness.signer.proof_with_body(
            &self.witness.key,
            &self.session.reference,
            0,
            action,
            payload.as_bytes(),
        );
        let mut cookie = format!("{SESSION}={}", self.session.reference);
        if let Some(oauth_cookie) = &self.oauth_cookie {
            cookie.push_str("; ");
            cookie.push_str(oauth_cookie);
        }
        let request = Request::post(path)
            .header(header::ORIGIN, ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookie)
            .header("dpop", proof)
            .body(Body::from(payload))?;
        self.send(request).await
    }

    async fn send(&self, mut request: Request<Body>) -> anyhow::Result<Response> {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 38080))));
        Ok(self.router.clone().oneshot(request).await?)
    }

    async fn start_and_callback(&mut self) -> anyhow::Result<()> {
        let response = self.operation(BrowserOperation::GithubLinkStart).await?;
        self.oauth_cookie = Some(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .filter_map(|cookie| cookie.to_str().ok()?.split(';').next())
                .find(|cookie| cookie.starts_with(&format!("{OAUTH}=")))
                .with_context(|| {
                    format!(
                        "Link START returned HTTP {} without the OAuth browser cookie",
                        response.status()
                    )
                })?
                .into(),
        );
        let body = response_json(response, StatusCode::OK).await?;
        let auth = url::Url::parse(
            body["authorization_url"]
                .as_str()
                .context("missing Link URL")?,
        )?;
        ensure!(
            auth.scheme() == "https" && auth.host_str() == Some("github.example.invalid"),
            "Link START must return the fixture GitHub destination"
        );
        let state = auth
            .query_pairs()
            .find(|(name, _)| name == "state")
            .map(|(_, value)| value)
            .context("Link must bind the OAuth state")?;
        let mut callback = url::Url::parse(&format!("{ORIGIN}/iam/api/auth/github/callback"))?;
        callback
            .query_pairs_mut()
            .append_pair("state", &state)
            .append_pair("code", "fixture-link");
        let response = self
            .send(
                Request::builder()
                    .method(Method::GET)
                    .uri(&callback[url::Position::BeforePath..])
                    .header(
                        header::COOKIE,
                        format!(
                            "{SESSION}={}; {}",
                            self.session.reference,
                            self.oauth_cookie
                                .as_deref()
                                .context("missing OAuth cookie")?
                        ),
                    )
                    .body(Body::empty())?,
            )
            .await?;
        ensure!(
            response.status() == StatusCode::SEE_OTHER
                && response
                    .headers()
                    .get(header::LOCATION)
                    .is_some_and(|location| location == "/account/settings"),
            "Link callback must return to settings without issuing credentials (status {})",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .all(|cookie| !cookie.as_bytes().starts_with(SESSION.as_bytes())),
            "Link callback must not create another session"
        );
        Ok(())
    }
}

async fn response_json(response: Response, expected: StatusCode) -> anyhow::Result<Value> {
    ensure!(
        response.status() == expected,
        "Link expected {expected}, got {}",
        response.status()
    );
    ensure!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .is_some_and(|v| v == "no-store"),
        "Link response must be private"
    );
    let bytes = to_bytes(response.into_body(), 4096).await?;
    serde_json::from_slice(&bytes).context("invalid fixture Link response")
}

async fn happy_path(browser: &mut LinkBrowser<'_>) -> anyhow::Result<()> {
    let witness = browser.witness;
    let owner = browser.session.owner;
    let before = snapshot(&witness.writer, owner).await?;
    browser.start_and_callback().await?;
    ensure!(
        snapshot(&witness.writer, owner).await? == before,
        "START and callback preparation must preserve all business rows"
    );
    for _ in 0..2 {
        let response = browser
            .operation(BrowserOperation::GithubLinkComplete)
            .await?;
        let preview = response_json(response, StatusCode::OK).await?;
        ensure!(
            preview
                == json!({
                    "state": "link_confirmation_required", "provider": "github",
                    "provider_login": "linkpreviewfixture", "email": SECONDARY,
                }),
            "COMPLETE may return only the prepared public display values"
        );
        ensure!(
            snapshot(&witness.writer, owner).await? == before,
            "COMPLETE must preserve all business rows until explicit confirmation"
        );
    }
    let response = browser
        .operation(BrowserOperation::GithubLinkConfirm)
        .await?;
    ensure!(
        response_json(response, StatusCode::OK).await?
            == json!({"state": "linked", "provider": "github"}),
        "CONFIRM must return the committed Link outcome"
    );
    ensure!(
        snapshot(&witness.writer, owner).await?.0 == before.0,
        "CONFIRM must preserve the existing profile, primary email and session"
    );
    assert_committed_link(witness, &browser.session).await
}

async fn refuses_conflicting_link(browser: &mut LinkBrowser<'_>, code: &str) -> anyhow::Result<()> {
    let before = snapshot(&browser.witness.writer, browser.session.owner).await?;
    browser.start_and_callback().await?;
    let response = browser
        .operation(BrowserOperation::GithubLinkComplete)
        .await?;
    let body = response_json(response, StatusCode::CONFLICT).await?;
    ensure!(
        body["error"]["code"] == code,
        "COMPLETE must report the expected private conflict without identifying the other account"
    );
    ensure!(
        snapshot(&browser.witness.writer, browser.session.owner).await? == before,
        "the conflict must not attach an identity or email to a different account"
    );
    Ok(())
}

async fn refuses_confirmation_after_authentication_ages(
    browser: &mut LinkBrowser<'_>,
) -> anyhow::Result<()> {
    browser.start_and_callback().await?;
    let response = browser
        .operation(BrowserOperation::GithubLinkComplete)
        .await?;
    let preview = response_json(response, StatusCode::OK).await?;
    ensure!(
        preview["state"] == "link_confirmation_required",
        "the provider confirmation must be ready before authentication ages"
    );

    let writer = &browser.witness.writer;
    let owner = browser.session.owner;
    let changed = writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE iam_browser_states SET created_at=clock_timestamp()-INTERVAL '10 minutes'
             WHERE user_id=$1 AND kind='session'",
            [owner.into()],
        ))
        .await?;
    ensure!(
        changed.rows_affected() == 1,
        "age exactly the fixture session"
    );
    let renewal = browser.operation(BrowserOperation::Renew).await?;
    ensure!(
        renewal.status() == StatusCode::NO_CONTENT,
        "the stale Link authentication must still have a renewable session"
    );
    let before = snapshot(writer, owner).await?;

    let response = browser
        .operation(BrowserOperation::GithubLinkConfirm)
        .await?;
    let refusal = response_json(response, StatusCode::CONFLICT).await?;
    ensure!(
        refusal["error"]["code"] == "reauthentication_required",
        "renewal must not restore freshness for Link confirmation"
    );
    ensure!(
        snapshot(writer, owner).await? == before,
        "stale confirmation must preserve the account, methods and session"
    );
    let invalidated = writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS attempts FROM iam_browser_link_attempts
             WHERE user_id=$1 AND status='invalidated'
             AND preparation_digest IS NULL AND preparation_payload IS NULL",
            [owner.into()],
        ))
        .await?
        .context("missing invalidated attempt count")?;
    ensure!(
        invalidated.try_get::<i64>("", "attempts")? == 1,
        "the refused attempt must be invalidated and its preparation erased"
    );
    Ok(())
}

async fn refuses_start(
    browser: &LinkBrowser<'_>,
    status: StatusCode,
    code: &str,
) -> anyhow::Result<()> {
    let before = snapshot(&browser.witness.writer, browser.session.owner).await?;
    let response = browser.operation(BrowserOperation::GithubLinkStart).await?;
    ensure!(
        response.headers().get(header::SET_COOKIE).is_none(),
        "refused START must not hand the browser an OAuth cookie"
    );
    let body = response_json(response, status).await?;
    ensure!(
        body["error"]["code"] == code && body.get("authorization_url").is_none(),
        "refused START must not hand the browser an authorization URL"
    );
    ensure!(
        snapshot(&browser.witness.writer, browser.session.owner).await? == before,
        "refused START must preserve all account and session rows"
    );
    Ok(())
}

pub(super) async fn exercise(
    witness: &Witness,
    pg: &LogicalPostgres,
    replay_password: &str,
) -> anyhow::Result<()> {
    let idp = IdpConnectFixtures::service().await;
    idp.reset().await;
    let authentication = link_authentication(SUBJECT, SECONDARY);
    idp.mock_authorize_browser_github().await;
    idp.mock_complete_success("github", authentication.tokens, authentication.profile)
        .await;
    let (router, administration, organization, connection) =
        Box::pin(app(pg, witness, replay_password, &idp.base_url(), false)).await?;
    let issuer = format!("{ORIGIN}/iam");
    let mut browser = LinkBrowser {
        router,
        witness,
        session: seed_session_for_issuer(witness, false, "agedconfirm", &issuer).await?,
        oauth_cookie: None,
    };
    refuses_confirmation_after_authentication_ages(&mut browser).await?;
    browser.oauth_cookie = None;
    browser.session = seed_session_for_issuer(witness, false, "recent", &issuer).await?;
    happy_path(&mut browser).await?;
    browser.oauth_cookie = None;
    refuses_start(&browser, StatusCode::CONFLICT, "provider_already_linked").await?;
    browser.session = seed_session_for_issuer(witness, false, "conflict", &issuer).await?;
    refuses_conflicting_link(&mut browser, "provider_already_linked").await?;
    ensure!(
        idp.endpoint_counts().await == [3, 3, 0, 0, 0],
        "the composition must authorize and exchange once per submitted attempt"
    );

    idp.reset().await;
    let email_conflict = link_authentication("876543214", SECONDARY);
    idp.mock_authorize_browser_github().await;
    idp.mock_complete_success("github", email_conflict.tokens, email_conflict.profile)
        .await;
    browser.session = seed_session_for_issuer(witness, false, "emailconflict", &issuer).await?;
    browser.oauth_cookie = None;
    refuses_conflicting_link(&mut browser, "provider_email_conflict").await?;
    ensure!(
        idp.endpoint_counts().await == [1, 1, 0, 0, 0],
        "the provider email conflict must still exchange the submitted provider result once"
    );

    idp.reset().await;
    idp.mock_authorize_authentication("github").await;
    browser.session = seed_session_for_issuer(witness, false, "downgrade", &issuer).await?;
    browser.oauth_cookie = None;
    refuses_start(
        &browser,
        StatusCode::SERVICE_UNAVAILABLE,
        "authentication_unavailable",
    )
    .await?;
    ensure!(
        idp.endpoint_counts().await == [1, 0, 0, 0, 0],
        "a provider URL that downgrades HTTPS must stop before authentication exchange"
    );
    browser.session = seed_session_for_issuer(witness, false, "localadmin", &issuer).await?;
    browser.oauth_cookie = None;
    Box::pin(work::exercise(
        browser,
        &idp,
        administration,
        organization,
        connection,
    ))
    .await
}
