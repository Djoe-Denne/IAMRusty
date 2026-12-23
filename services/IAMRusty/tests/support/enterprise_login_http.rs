//! Composed IAM Login with the accounts just registered by the signed Signup
//! fixture. Only the external `OAuthConnect` collaborator is mocked.
use super::{
    cookie, link_authentication, response_json, selection, work_provider, Browser,
    IdpConnectMockService, Operator, Signer, Witness, ORIGIN, SESSION,
};
use anyhow::{ensure, Context as _};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
    response::Response,
    Router,
};
use sea_orm::{
    ConnectionTrait as _, DatabaseBackend, DatabaseTransaction, Statement, TransactionTrait as _,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, net::SocketAddr};
use tower::ServiceExt as _;

const GENERATION: &str = "__Host-oodhive_work_generation";

#[derive(Default)]
struct Jar(BTreeMap<String, String>);

impl Jar {
    fn remember(&mut self, response: &Response) -> anyhow::Result<()> {
        for header in response.headers().get_all(header::SET_COOKIE) {
            let mut fields = header.to_str()?.split(';').map(str::trim);
            let (name, value) = fields
                .next()
                .and_then(|item| item.split_once('='))
                .context("missing Login cookie pair")?;
            let attributes: Vec<_> = fields.collect();
            for expected in ["HttpOnly", "Secure", "Path=/", "SameSite=Lax"] {
                ensure!(attributes.contains(&expected), "wrong Login cookie scope");
            }
            if attributes.contains(&"Max-Age=0") {
                ensure!(value.is_empty());
                self.0.remove(name);
            } else {
                ensure!(!value.is_empty());
                self.0.insert(name.to_owned(), value.to_owned());
            }
        }
        Ok(())
    }

    fn cookies(&self) -> String {
        self.0
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

struct Tab {
    signer: Signer,
    selector: Option<String>,
}

impl Tab {
    fn new() -> Self {
        Self {
            signer: Signer::new(),
            selector: None,
        }
    }

    async fn post(
        &self,
        router: &Router,
        cookies: &str,
        route: &str,
        body: Value,
        proof: Option<&str>,
    ) -> anyhow::Result<Response> {
        let mut builder = Request::post(format!("/iam/api/browser/{route}"))
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin");
        if !cookies.is_empty() {
            builder = builder.header(header::COOKIE, cookies);
        }
        if let Some(key) = &self.selector {
            builder = builder.header("x-oodhive-login-key", key.as_str());
        }
        if let Some(proof) = proof {
            builder = builder.header("dpop", proof);
        }
        let mut request = builder.body(Body::from(body.to_string()))?;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 2], 38082))));
        Ok(router.clone().oneshot(request).await?)
    }

    async fn challenge(
        &mut self,
        router: &Router,
        jar: &mut Jar,
        route: &str,
        expected_body: &Value,
    ) -> anyhow::Result<String> {
        let mut body = json!({"operation":route.replace('/', "_")});
        if route != "complete" {
            body["public_jwk"] = serde_json::from_str(&self.signer.public_jwk)?;
        }
        let response = self
            .post(router, &jar.cookies(), "challenge", body, None)
            .await?;
        ensure!(cookie(&response, SESSION).is_none());
        if jar.0.contains_key(GENERATION) {
            ensure!(
                cookie(&response, GENERATION).is_none(),
                "sibling reset the generation"
            );
        }
        jar.remember(&response)?;
        let challenge = response_json(response, StatusCode::OK).await?;
        ensure!(jar.0.contains_key(GENERATION));
        if route == "enterprise/start" {
            self.selector = Some(
                challenge["key_id"]
                    .as_str()
                    .context("missing Login selector")?
                    .into(),
            );
        }
        self.signer.signup_proof_with_body(
            challenge["nonce"].as_str().context("missing Login nonce")?,
            route,
            expected_body.to_string().as_bytes(),
        )
    }

    async fn provider(
        &mut self,
        router: &Router,
        jar: &mut Jar,
        slug: &str,
        body: Value,
    ) -> anyhow::Result<()> {
        let route = if slug == "github" {
            "github/start"
        } else {
            "enterprise/start"
        };
        let proof = self.challenge(router, jar, route, &body).await?;
        let response = self
            .post(router, &jar.cookies(), route, body, Some(&proof))
            .await?;
        ensure!(cookie(&response, SESSION).is_none());
        jar.remember(&response)?;
        let result = response_json(response, StatusCode::OK).await?;
        let url = url::Url::parse(
            result["authorization_url"]
                .as_str()
                .context("no Login URL")?,
        )?;
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .context("no state")?
            .1;
        let mut browser = Browser::new(router, &self.signer, "login");
        browser.cookies = jar.cookies();
        let callback = browser
            .callback(&format!("{slug}/callback"), &state, false)
            .await?;
        ensure!(
            callback.status() == StatusCode::SEE_OTHER,
            "Login callback failed: {}",
            callback.status()
        );
        ensure!(cookie(&callback, SESSION).is_none());
        jar.remember(&callback)?;
        Ok(())
    }
}

async fn session_count(witness: &Witness) -> anyhow::Result<i64> {
    let row = witness
        .writer
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS n FROM iam_browser_states WHERE kind='session'",
        ))
        .await?
        .context("no Login count")?;
    Ok(row.try_get("", "n")?)
}

async fn winner_is_live(witness: &Witness, reference: &str, user: &Value) -> anyhow::Result<()> {
    let owner: uuid::Uuid = serde_json::from_value(user["id"].clone())?;
    let digest = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let admitted = witness
        .writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 FROM iam_browser_states s JOIN iam_browser_session_admission a
         USING (reference_hash) WHERE s.reference_hash=$1 AND s.kind='session'
           AND s.user_id=$2 AND a.user_id=$2 AND NOT s.terminated AND NOT a.terminated",
            [digest.into(), owner.into()],
        ))
        .await?;
    ensure!(admitted.is_some(), "loser displaced or revoked the winner");
    Ok(())
}

async fn check_outcome(
    witness: &Witness,
    before: i64,
    jar: &mut Jar,
    success: Response,
    username: &str,
    denied: Response,
) -> anyhow::Result<()> {
    let reference = cookie(&success, SESSION)
        .context("no winning Login")?
        .to_owned();
    jar.remember(&success)?;
    ensure!(!jar.0.contains_key(GENERATION));
    let authenticated = response_json(success, StatusCode::OK).await?;
    ensure!(
        authenticated["state"] == "authenticated" && authenticated["user"]["username"] == username
    );
    ensure!(!denied.headers().contains_key(header::SET_COOKIE));
    let refused = response_json(denied, StatusCode::CONFLICT).await?;
    ensure!(refused["error"]["code"] == "flow_unavailable");
    ensure!(session_count(witness).await? == before + 1);
    winner_is_live(witness, &reference, &authenticated["user"]).await
}

async fn mixed(
    router: &Router,
    witness: &Witness,
    entry: &Value,
    enterprise_first: bool,
    enterprise_wins: bool,
    password: bool,
) -> anyhow::Result<()> {
    let mut jar = Jar::default();
    let mut work = Tab::new();
    let mut ordinary = Tab::new();
    let before = session_count(witness).await?;
    if enterprise_first {
        work.provider(router, &mut jar, "orion", entry.clone())
            .await?;
    }
    let ordinary_route = if password { "password" } else { "complete" };
    if !password {
        ordinary
            .provider(router, &mut jar, "github", json!({}))
            .await?;
    }
    let ordinary_body = if password {
        json!({"email":"never-authenticate@example.invalid", "password":"unused"})
    } else {
        json!({})
    };
    let ordinary_proof = ordinary
        .challenge(router, &mut jar, ordinary_route, &ordinary_body)
        .await?;
    if !enterprise_first {
        work.provider(router, &mut jar, "orion", entry.clone())
            .await?;
    }
    let work_proof = work
        .challenge(router, &mut jar, "complete", &json!({}))
        .await?;
    let (winner, first, username, loser, last) = if enterprise_wins {
        (&work, &work_proof, "verified", &ordinary, &ordinary_proof)
    } else {
        (
            &ordinary,
            &ordinary_proof,
            "workoperator",
            &work,
            &work_proof,
        )
    };
    // Both proofs and both requests have the original cookie set. The late
    // request cannot rely on the winner's Set-Cookie reaching the browser.
    let stale = jar.cookies();
    let success = winner
        .post(router, &stale, "complete", json!({}), Some(first))
        .await?;
    // A closed generation is rejected before password authentication. No
    // credentials for a real password account are required for this negative.
    let denied = loser
        .post(router, &stale, ordinary_route, ordinary_body, Some(last))
        .await?;
    check_outcome(witness, before, &mut jar, success, username, denied).await
}

async fn release_after_both_wait(lock: DatabaseTransaction) -> anyhow::Result<()> {
    // The witness pool has one connection, separate from IAM's pool. Observe
    // live lock waits on the holder itself, including a queued second waiter.
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let row = lock
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    "WITH RECURSIVE blocked(pid) AS (
                         SELECT pg_backend_pid()
                         UNION
                         SELECT l.pid FROM pg_locks l JOIN blocked b
                           ON b.pid = ANY(pg_blocking_pids(l.pid)) WHERE NOT l.granted
                     )
                     SELECT COUNT(*) AS waiters FROM blocked WHERE pid <> pg_backend_pid()",
                ))
                .await?
                .context("missing Login lock observation")?;
            if row.try_get::<i64>("", "waiters")? >= 2 {
                return Ok::<(), anyhow::Error>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("both enterprise completions must reach the writer barrier")??;
    lock.commit().await?;
    Ok(())
}

async fn concurrent_enterprise(
    router: &Router,
    witness: &Witness,
    entry: &Value,
) -> anyhow::Result<()> {
    let mut jar = Jar::default();
    let mut left = Tab::new();
    let mut right = Tab::new();
    let before = session_count(witness).await?;
    left.provider(router, &mut jar, "orion", entry.clone())
        .await?;
    right
        .provider(router, &mut jar, "orion", entry.clone())
        .await?;
    let first = left
        .challenge(router, &mut jar, "complete", &json!({}))
        .await?;
    let second = right
        .challenge(router, &mut jar, "complete", &json!({}))
        .await?;
    let cookies = jar.cookies();

    let lock = witness.writer.begin().await?;
    lock.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT id FROM users WHERE username='verified' FOR UPDATE",
    ))
    .await?
    .context("missing signed-up work user")?;
    let (a, b, ()) = tokio::try_join!(
        left.post(router, &cookies, "complete", json!({}), Some(&first)),
        right.post(router, &cookies, "complete", json!({}), Some(&second)),
        release_after_both_wait(lock),
    )?;
    let (success, denied) = if a.status() == StatusCode::OK {
        (a, b)
    } else {
        (b, a)
    };
    check_outcome(witness, before, &mut jar, success, "verified", denied).await
}

pub(super) async fn exercise(
    router: &Router,
    witness: &Witness,
    operator: &Operator,
    idp: &IdpConnectMockService,
) -> anyhow::Result<()> {
    let (_, entry) = selection(operator).await?;
    work_provider(idp, "verified", Some("verified-work@example.invalid"), true).await;
    Box::pin(concurrent_enterprise(router, witness, &entry)).await?;
    let operator = link_authentication("876544321", "operator-signup@example.invalid");
    idp.mock_authorize_browser_github().await;
    idp.mock_complete_success("github", operator.tokens, operator.profile)
        .await;
    for enterprise_first in [true, false] {
        for enterprise_wins in [true, false] {
            Box::pin(mixed(
                router,
                witness,
                &entry,
                enterprise_first,
                enterprise_wins,
                false,
            ))
            .await?;
        }
        Box::pin(mixed(router, witness, &entry, enterprise_first, true, true)).await?;
    }
    Ok(())
}
