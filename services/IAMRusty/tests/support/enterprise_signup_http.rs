//! Composed IAM with an isolated `OAuthConnect` v2 collaborator. Both the
//! operator session and the new account come from signed browser Signup.
//! No Test result, session, authentication evidence or link is seeded.
use super::{
    super::{
        super::{
            install_if_present, provision_roles, witness, LogicalPostgres, Session, Signer, Witness,
        },
        app,
    },
    link_authentication, response_json, IdpConnectMockService, LinkBrowser, Operator, WorkReply,
    WorkRequest, OAUTH, ORIGIN, SESSION,
};
use crate::fixtures::idp_connect::IdpConnectFixtures;
use anyhow::{ensure, Context as _};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
    response::Response,
    Router,
};
use futures::FutureExt as _;
use iam_domain::port::browser_session::BrowserOperation;
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::{fmt::Write as _, net::SocketAddr, panic::AssertUnwindSafe, time::Duration};
use tower::ServiceExt as _;
use uuid::Uuid;

#[path = "enterprise_login_http.rs"]
mod login_tabs;

const PENDING: &str = "__Host-oodhive_login";
const EMAIL: &str = "manual-work-signup@example.invalid";

struct Browser<'a> {
    router: &'a Router,
    signer: &'a Signer,
    cookies: String,
    method: &'static str,
}

fn cookie<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next()?.split_once('='))
        .find_map(|(key, value)| (key == name && !value.is_empty()).then_some(value))
}

impl<'a> Browser<'a> {
    const fn new(router: &'a Router, signer: &'a Signer, method: &'static str) -> Self {
        Self {
            router,
            signer,
            method,
            cookies: String::new(),
        }
    }

    async fn post(&self, path: &str, body: Value, proof: Option<&str>) -> anyhow::Result<Response> {
        let mut builder = Request::post(format!("/iam/api/browser/{path}"))
            .header(header::ORIGIN, ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json");
        if !self.cookies.is_empty() {
            builder = builder.header(header::COOKIE, &self.cookies);
        }
        if let Some(proof) = proof {
            builder = builder.header("dpop", proof);
        }
        let mut request = builder.body(Body::from(body.to_string()))?;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 38081))));
        Ok(self.router.clone().oneshot(request).await?)
    }

    async fn proof(&mut self, action: &str, expected_body: &Value) -> anyhow::Result<String> {
        let route = format!("{}/signup/{action}", self.method);
        let mut body = json!({"operation":route.replace('/', "_")});
        if action == "start" {
            body["public_jwk"] = serde_json::from_str(&self.signer.public_jwk)?;
        }
        let challenge = self.post("challenge", body, None).await?;
        ensure!(cookie(&challenge, SESSION).is_none());
        if action == "start" {
            if !self.cookies.is_empty() {
                self.cookies.push_str("; ");
            }
            write!(
                self.cookies,
                "{PENDING}={}",
                cookie(&challenge, PENDING).context("no pending binding")?
            )?;
        }
        let challenge = response_json(challenge, StatusCode::OK).await?;
        self.signer.signup_proof_with_body(
            challenge["nonce"].as_str().context("missing nonce")?,
            &route,
            expected_body.to_string().as_bytes(),
        )
    }

    async fn signed(&mut self, action: &str, input: Value) -> anyhow::Result<Response> {
        let route = format!("{}/signup/{action}", self.method);
        let proof = self.proof(action, &input).await?;
        let response = self.post(&route, input, Some(&proof)).await?;
        if action != "confirm" || response.status() != StatusCode::OK {
            ensure!(cookie(&response, SESSION).is_none());
        }
        Ok(response)
    }

    async fn callback(&self, path: &str, state: &str, cancel: bool) -> anyhow::Result<Response> {
        let mut uri = url::Url::parse(&format!("{ORIGIN}/iam/api/auth/{path}"))?;
        uri.query_pairs_mut().append_pair("state", state);
        if cancel {
            uri.query_pairs_mut().append_pair("error", "access_denied");
        } else {
            uri.query_pairs_mut().append_pair("code", "fixture-signup");
        }
        let request = Request::get(&uri[url::Position::BeforePath..])
            .header(header::COOKIE, &self.cookies)
            .body(Body::empty())?;
        Ok(self.router.clone().oneshot(request).await?)
    }

    async fn round_trip(&mut self, input: Value, cancel: bool) -> anyhow::Result<()> {
        let response = self.signed("start", input).await?;
        let oauth = cookie(&response, OAUTH).context("no OAuth binding")?;
        write!(self.cookies, "; {OAUTH}={oauth}")?;
        let body = response_json(response, StatusCode::OK).await?;
        let url = url::Url::parse(
            body["authorization_url"]
                .as_str()
                .context("no authorization URL")?,
        )?;
        let (slug, destination) = if self.method == "github" {
            ("github", "/signup/complete")
        } else {
            ("orion", "/signup/complete?method=work")
        };
        let expected = format!("{ORIGIN}/iam/api/auth/{slug}/signup-callback");
        ensure!(url
            .query_pairs()
            .any(|(k, v)| k == "redirect_uri" && v == expected));
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .context("missing state")?
            .1;
        let path = format!("{slug}/signup-callback");
        ensure!(self
            .callback(&format!("{slug}/callback"), &state, cancel)
            .await?
            .status()
            .is_client_error());
        let callback = self.callback(&path, &state, cancel).await?;
        ensure!(callback.status() == StatusCode::SEE_OTHER);
        ensure!(callback
            .headers()
            .get(header::LOCATION)
            .is_some_and(|v| v == destination));
        ensure!(cookie(&callback, SESSION).is_none());
        ensure!(self
            .callback(&path, &state, cancel)
            .await?
            .status()
            .is_client_error());
        Ok(())
    }

    async fn confirm(&mut self, input: Value) -> anyhow::Result<Session> {
        let response = self.signed("confirm", input.clone()).await?;
        let reference = cookie(&response, SESSION)
            .context("no first session")?
            .to_owned();
        let result = response_json(response, StatusCode::OK).await?;
        ensure!(
            result["state"] == "authenticated" && result["user"]["username"] == input["username"]
        );
        ensure!(result.get("access_token").is_none() && result.get("refresh_token").is_none());
        let owner = serde_json::from_value(result["user"]["id"].clone())?;
        Ok(Session { owner, reference })
    }
}

async fn operator_session(
    router: &Router,
    witness: &Witness,
    idp: &IdpConnectMockService,
) -> anyhow::Result<Session> {
    idp.reset().await;
    let operator = link_authentication("876544321", "operator-signup@example.invalid");
    idp.mock_authorize_browser_github().await;
    idp.mock_complete_success("github", operator.tokens, operator.profile)
        .await;
    let mut browser = Browser::new(router, &witness.signer, "github");
    browser.round_trip(json!({}), false).await?;
    let preview =
        response_json(browser.signed("complete", json!({})).await?, StatusCode::OK).await?;
    ensure!(preview["state"] == "signup_required");
    browser.confirm(json!({"username":"workoperator"})).await
}

async fn work_provider(
    idp: &IdpConnectMockService,
    subject: &str,
    email: Option<&str>,
    verified: bool,
) {
    idp.reset().await;
    let mut auth = link_authentication(subject, "unused@example.invalid");
    auth.profile.email = email.map(str::to_owned);
    auth.profile.email_verified = verified;
    idp.mock_authorize_browser_work("orion").await;
    idp.mock_complete_success("orion", auth.tokens, auth.profile)
        .await;
}

async fn selection(operator: &Operator) -> anyhow::Result<(Uuid, Value)> {
    let reference_id = Uuid::new_v4();
    let WorkReply::Reference {
        entry: Some(entry), ..
    } = operator
        .call(WorkRequest::IssueReference {
            reference_id,
            expires_at: chrono::Utc::now().timestamp() + 300,
        })
        .await?
    else {
        anyhow::bail!("no organization entry")
    };
    Ok((
        reference_id,
        json!({"entry":entry,"connection_id":operator.connection}),
    ))
}

async fn snapshot(witness: &Witness) -> anyhow::Result<String> {
    let row = witness.writer.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT json_build_array((SELECT COUNT(*) FROM users),(SELECT COUNT(*) FROM identities),
         (SELECT COUNT(*) FROM user_emails),(SELECT COUNT(*) FROM provider_tokens),
         (SELECT COUNT(*) FROM iam_browser_states WHERE kind='session'),
         (SELECT COUNT(*) FROM iam_browser_session_admission))::text AS snapshot"
    )).await?.context("no signup business snapshot")?;
    Ok(row.try_get("", "snapshot")?)
}

async fn refusals(router: &Router, operator: &Operator, witness: &Witness) -> anyhow::Result<()> {
    let before = snapshot(witness).await?;
    let (reference_id, body) = selection(operator).await?;
    let signer = Signer::new();
    let mut browser = Browser::new(router, &signer, "enterprise");
    let response = browser
        .post(
            "enterprise/connections",
            json!({"entry":body["entry"]}),
            None,
        )
        .await?;
    let choices = response_json(response, StatusCode::OK).await?;
    ensure!(choices["connections"][0]["signup_available"] == true);
    ensure!(
        browser
            .post("enterprise/signup/start", body.clone(), None)
            .await?
            .status()
            == StatusCode::UNAUTHORIZED
    );
    browser.round_trip(body.clone(), true).await?;
    let denied = response_json(
        browser.signed("complete", json!({})).await?,
        StatusCode::BAD_REQUEST,
    )
    .await?;
    ensure!(denied["error"]["code"] == "provider_cancelled");
    for cancel in [true, false] {
        let key = Signer::new();
        let mut browser = Browser::new(router, &key, "enterprise");
        browser.round_trip(body.clone(), false).await?;
        let challenge = json!({"operation":"enterprise_signup_confirm"});
        let early = browser.post("challenge", challenge.clone(), None).await?;
        ensure!(early.status() == StatusCode::CONFLICT);
        response_json(browser.signed("complete", json!({})).await?, StatusCode::OK).await?;
        if cancel {
            ensure!(browser.signed("cancel", json!({})).await?.status() == StatusCode::NO_CONTENT);
            ensure!(
                browser.post("challenge", challenge, None).await?.status() == StatusCode::CONFLICT
            );
        } else {
            operator
                .call(WorkRequest::RevokeReference { reference_id })
                .await?;
            let confirm = browser
                .signed("confirm", json!({"username":"withdrawn","email":EMAIL}))
                .await?;
            let rejected = response_json(confirm, StatusCode::CONFLICT).await?;
            ensure!(rejected["error"]["code"] == "flow_unavailable");
        }
    }
    ensure!(snapshot(witness).await? == before);
    Ok(())
}

async fn signup(
    browser: &mut Browser<'_>,
    witness: &Witness,
    operator: &Operator,
    name: &str,
    email: Option<&str>,
    verified: bool,
) -> anyhow::Result<()> {
    let (_, body) = selection(operator).await?;
    let before = snapshot(witness).await?;
    browser.round_trip(body, false).await?;
    for _ in 0..2 {
        let result =
            response_json(browser.signed("complete", json!({})).await?, StatusCode::OK).await?;
        ensure!(
            result
                == json!({"state":"signup_required", "username_suggestion":"linkpreviewfixture",
            "email_required":email.is_none(),"email":email})
        );
    }
    let mut input = json!({"username":name});
    if email.is_none() {
        input["email"] = json!(EMAIL);
    } else {
        let response = browser
            .signed("confirm", json!({"username":name,"email":EMAIL}))
            .await?;
        ensure!(response.status() == StatusCode::BAD_REQUEST);
    }
    ensure!(snapshot(witness).await? == before);
    let session = browser.confirm(input).await?;
    let row = witness.writer.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS n FROM users u JOIN user_emails e ON e.user_id=u.id AND e.is_primary
         JOIN identities i ON i.user_id=u.id AND i.kind='platform'
         JOIN provider_tokens p ON p.user_id=u.id JOIN iam_browser_session_admission a ON a.user_id=u.id
         JOIN iam_browser_states b ON b.reference_hash=a.reference_hash AND b.kind='session'
         WHERE u.id=$1 AND e.email=$2 AND e.is_verified=$3 AND p.work_connection_id=$4
         AND p.provider='orion' AND p.provider_user_id=$5 AND p.access_token IS NULL
         AND p.refresh_token IS NULL AND p.expires_in IS NULL AND NOT a.terminated",
        [session.owner.into(),email.unwrap_or(EMAIL).into(),verified.into(),operator.connection.into(),name.into()],
    )).await?.context("missing account evidence")?;
    ensure!(row.try_get::<i64>("", "n")? == 1);
    let stale = browser
        .post(
            "challenge",
            json!({"operation":"enterprise_signup_confirm"}),
            None,
        )
        .await?;
    ensure!(stale.status() == StatusCode::CONFLICT);
    Ok(())
}

async fn logout_retaining_cookie(operator: &LinkBrowser<'_>) -> anyhow::Result<String> {
    let signer = Signer::new();
    let mut browser = Browser::new(&operator.router, &signer, "enterprise");
    browser.cookies = format!("{SESSION}={}", operator.session.reference);
    let input = json!({
        "operation":"enterprise_signup_start",
        "public_jwk":serde_json::from_str::<Value>(&signer.public_jwk)?,
    });
    let refused = browser.post("challenge", input, None).await?;
    ensure!(!refused.headers().contains_key(header::SET_COOKIE));
    let error = response_json(refused, StatusCode::CONFLICT).await?;
    ensure!(error["error"]["code"] == "flow_unavailable");
    let logout = operator.operation(BrowserOperation::Logout).await?;
    ensure!(logout.status() == StatusCode::NO_CONTENT);
    ensure!(!logout.headers().contains_key(header::SET_COOKIE));
    Ok(browser.cookies)
}

async fn preparation_state(witness: &Witness, cookies: &str) -> anyhow::Result<(bool, bool)> {
    let reference = cookies
        .split("; ")
        .find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == PENDING).then_some(value)
        })
        .context("missing pending binding")?;
    let hash = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let row = witness.writer.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT o.preparation_digest IS NOT NULL AND o.preparation_payload IS NOT NULL AS staged,
                o.preparation_digest IS NULL AND o.preparation_payload IS NULL
                    AND b.guided_existing AND b.kind='consumed' AS discarded
         FROM iam_browser_signup_transactions s JOIN iam_browser_states b USING(reference_hash)
         JOIN oauth_transactions o ON o.id=s.transaction_id
         WHERE s.reference_hash=$1 AND o.provider='orion' AND o.operation='signup'",
        [hash.into()],
    )).await?.context("missing work Signup preparation")?;
    Ok((row.try_get("", "staged")?, row.try_get("", "discarded")?))
}

async fn occupied_manual_address(
    router: &Router,
    witness: &Witness,
    operator: &Operator,
    idp: &IdpConnectMockService,
) -> anyhow::Result<()> {
    work_provider(idp, "manualconflict", None, false).await;
    let before = snapshot(witness).await?;
    let signer = Signer::new();
    let mut browser = Browser::new(router, &signer, "enterprise");
    browser
        .round_trip(selection(operator).await?.1, false)
        .await?;
    let metadata =
        response_json(browser.signed("complete", json!({})).await?, StatusCode::OK).await?;
    ensure!(metadata["email_required"] == true);
    ensure!(preparation_state(witness, &browser.cookies).await? == (true, false));
    // Both proofs are fresh and unspent when the conflicting confirmation commits.
    let retry_body = json!({"username":"manualconflict","email":"unused@example.invalid"});
    let preview = browser.proof("complete", &json!({})).await?;
    let retry = browser.proof("confirm", &retry_body).await?;
    let occupied = browser
        .signed(
            "confirm",
            json!({"username":"manualconflict","email":EMAIL}),
        )
        .await?;
    let error = response_json(occupied, StatusCode::CONFLICT).await?;
    ensure!(error["error"]["code"] == "existing_account");
    ensure!(preparation_state(witness, &browser.cookies).await? == (false, true));
    for (action, proof, body) in [
        ("complete", preview, json!({})),
        ("confirm", retry, retry_body),
    ] {
        let response = browser
            .post(&format!("enterprise/signup/{action}"), body, Some(&proof))
            .await?;
        ensure!(cookie(&response, SESSION).is_none());
        let error = response_json(response, StatusCode::CONFLICT).await?;
        ensure!(error["error"]["code"] == "flow_unavailable");
        let challenge = browser
            .post(
                "challenge",
                json!({"operation":format!("enterprise_signup_{action}")}),
                None,
            )
            .await?;
        ensure!(challenge.status() == StatusCode::CONFLICT);
    }
    ensure!(snapshot(witness).await? == before);
    ensure!(idp.endpoint_counts().await == [1, 1, 0, 0, 0]);
    Ok(())
}

async fn scenarios(
    router: &Router,
    witness: &Witness,
    operator: &Operator,
    idp: &IdpConnectMockService,
    operator_browser: &LinkBrowser<'_>,
) -> anyhow::Result<()> {
    work_provider(idp, "uncommitted", None, false).await;
    refusals(router, operator, witness).await?;
    ensure!(idp.endpoint_counts().await == [3, 2, 0, 0, 0]);
    for (name, email, verified) in [
        ("manualsignup", None, false),
        ("supplied", Some("unverified-work@example.invalid"), false),
        ("verified", Some("verified-work@example.invalid"), true),
    ] {
        work_provider(idp, name, email, verified || email.is_none()).await;
        let signer = Signer::new();
        let mut browser = Browser::new(router, &signer, "enterprise");
        if email.is_none() {
            browser.cookies = logout_retaining_cookie(operator_browser).await?;
        }
        signup(&mut browser, witness, operator, name, email, verified).await?;
        ensure!(idp.endpoint_counts().await == [1, 1, 0, 0, 0]);
    }
    Box::pin(occupied_manual_address(router, witness, operator, idp)).await?;
    let before = snapshot(witness).await?;
    for (name, code) in [
        ("manualsignup", "provider_sign_in_required"),
        ("different", "existing_account"),
    ] {
        work_provider(idp, name, Some(EMAIL), true).await;
        let key = Signer::new();
        let mut browser = Browser::new(router, &key, "enterprise");
        browser
            .round_trip(selection(operator).await?.1, false)
            .await?;
        let result = response_json(
            browser.signed("complete", json!({})).await?,
            StatusCode::CONFLICT,
        )
        .await?;
        ensure!(result["error"]["code"] == code);
    }
    ensure!(snapshot(witness).await? == before);
    Box::pin(login_tabs::exercise(router, witness, operator, idp)).await?;
    Ok(())
}

async fn exercise(pg: &mut LogicalPostgres) -> anyhow::Result<()> {
    pg.initialize().await?;
    let ledger = pg.subscriber.as_ref().context("missing replay owner")?;
    let (password, _) = provision_roles(ledger).await;
    install_if_present(ledger).await;
    let witness = witness(pg, &password).await?;
    let idp = IdpConnectFixtures::service().await;
    let (router, capability, organization, connection) =
        Box::pin(app(pg, &witness, &password, &idp.base_url(), true)).await?;
    let session = operator_session(&router, &witness, &idp).await?;
    let operator = Operator {
        capability,
        organization,
        connection,
        actor: PrincipalRef::new(format!("{ORIGIN}/iam"), session.owner)
            .map_err(|_| anyhow::anyhow!("invalid operator"))?,
    };
    let mut browser = LinkBrowser {
        router: router.clone(),
        witness: &witness,
        session,
        oauth_cookie: None,
    };
    operator.create().await?;
    work_provider(&idp, "testoperator", None, false).await;
    operator.test(&mut browser, 1, false).await?;
    ensure!(idp.endpoint_counts().await == [1, 1, 0, 0, 0]);
    Box::pin(scenarios(&router, &witness, &operator, &idp, &browser)).await
}

#[tokio::test]
#[serial_test::serial]
async fn enterprise_signup_requires_explicit_confirmation_and_current_work_admission(
) -> anyhow::Result<()> {
    let mut pg = LogicalPostgres::start_with_tls().await?;
    let outcome = AssertUnwindSafe(tokio::time::timeout(
        Duration::from_secs(180),
        Box::pin(exercise(&mut pg)),
    ))
    .catch_unwind()
    .await;
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned Signup PostgreSQL cleanup failed; parent must reconcile tracked IDs");
    }
    match outcome {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(result) => result.context("Signup HTTP witness exceeded its deadline")??,
    }
    cleanup
}
