//! A wire-only SCIM client against the native HTTPS service and PostgreSQL.

use super::{fixtures, ready_client, write, Lab};
use anyhow::{anyhow, ensure, Context, Result};
use reqwest::{header, Client, Method, Response, StatusCode};
use rustycog::http::HttpShutdownBudget;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{path::Path, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;
use work_connect_configuration::{Config, ScimSource};
use work_connect_domain::{
    digest,
    provisioning::{
        administration::{Action, Intent, Proposal, Request, Reviewer},
        Reason, Scope,
    },
};
use work_connect_setup::{AppBuilder, DirectoryControl};

const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const PATCH: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

#[tokio::test]
#[serial_test::serial]
async fn scoped_conditional_scim_updates_are_atomic_and_recoverable() -> Result<()> {
    let mut lab = Lab::new();
    let result = exercise(&mut lab).await;
    lab.close().await?;
    result
}

fn source(dir: &Path, token: &str, scope: Scope) -> Result<ScimSource> {
    Ok(ScimSource {
        login: None,
        organization: scope.organization,
        population: scope.population,
        source: scope.source,
        fingerprint: [11; 32],
        epoch: 1,
        config_revision: 1,
        token_file: write(dir, &Uuid::new_v4().to_string(), token)?,
        previous_token_file: None,
    })
}

fn scope() -> Scope {
    Scope {
        organization: Uuid::new_v4(),
        population: Uuid::new_v4(),
        source: Uuid::new_v4(),
    }
}

const fn request(scope: Scope, action: Action) -> Request {
    Request {
        organization: scope.organization,
        profile: scope.source,
        population: scope.population,
        action,
    }
}

async fn enroll(control: &DirectoryControl, scope: Scope) -> Result<()> {
    let subject = Uuid::new_v4();
    let intent = Intent {
        enrollment_id: Uuid::new_v4(),
        intent_fingerprint: [17; 32],
    };
    let command = |subject| {
        request(
            scope,
            Action::Enroll {
                intent,
                subject,
                issuer: "https://iam.example".into(),
            },
        )
    };
    let foreign = Scope {
        source: Uuid::new_v4(),
        ..scope
    };
    ensure!(matches!(
        control.execute(request(foreign, Action::Inspect)).await,
        Err(Reason::Denied)
    ));
    for _ in 0..2 {
        let reply = control
            .execute(command(subject))
            .await
            .map_err(|why| anyhow!("enroll: {why:?}"))?;
        ensure!(
            reply.enrollment == Some(intent) && reply.binding.scope == scope && reply.cursor == 0
        );
    }
    ensure!(matches!(
        control.execute(command(Uuid::new_v4())).await,
        Err(Reason::Conflict)
    ));
    Ok(())
}

async fn exercise(lab: &mut Lab) -> Result<()> {
    let writer = lab.writer().await?;
    let pool = PgPool::connect(&writer).await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let mut config: Config = toml::from_str(include_str!("../../config/example.toml"))?;
    config.connections.clear();
    config.server.host = "127.0.0.1".into();
    config.server.tls_port = fixtures::free_port()?;
    let tls = fixtures::certificates(312)?;
    config.server.tls_cert_path = write(path, "listener.crt", &tls.leaf)?
        .to_string_lossy()
        .into_owned();
    config.server.tls_key_path = write(path, "listener.key", &tls.key)?
        .to_string_lossy()
        .into_owned();
    let origin = format!("https://127.0.0.1:{}", config.server.tls_port);
    config.origin.clone_from(&origin);
    config.database_url_file = write(path, "writer", &writer)?;
    let token = digest(&Uuid::new_v4().to_string());
    let other = digest(&Uuid::new_v4().to_string());
    let local_scope = scope();
    let foreign_scope = scope();
    config.scim.push(source(path, &token, local_scope)?);
    config.scim.push(source(path, &other, foreign_scope)?);
    let organization = local_scope.organization;
    let app = AppBuilder::new(config).build().await?;
    let mut server = app.start().await?;
    let result = async {
        let client = ready_client(&origin, &tls.ca).await?;
        let base = format!("{origin}/work-connect/scim/v2");
        let foreign = Wire {
            client: &client,
            base: &base,
            token: &other,
        };
        let local = Wire {
            client: &client,
            base: &base,
            token: &token,
        };
        let control = app.directory_control();
        let unknown = format!("Users/{}", Uuid::new_v4());
        ensure!(local.get(&unknown).await?.status() == StatusCode::UNAUTHORIZED);
        enroll(&control, local_scope).await?;
        enroll(&control, foreign_scope).await?;
        let resource = local.identity(&foreign).await?;
        local.membership(&resource).await?;
        local
            .withdraw(&resource, &control, local_scope, &pool)
            .await?;
        evidence(&pool, organization).await?;
        let report = control
            .execute(request(local_scope, Action::Report))
            .await
            .map_err(|why| anyhow!("report: {why:?}"))?;
        ensure!(report.revision == 9 && report.cursor == 8 && report.state == "complete");
        ensure!(
            report.report.is_some_and(|r| r.counts.withdrawals == 1) && report.groups.is_empty()
        );
        let denied = client
            .get(format!("{base}/Users/{resource}"))
            .bearer_auth(&token)
            .header(header::COOKIE, "unrelated=browser")
            .send()
            .await?;
        ensure!(denied.status() == StatusCode::UNAUTHORIZED);
        sqlx::query(
            "UPDATE work_connect_provisioning_bindings SET enabled=false WHERE organization_id=$1",
        )
        .bind(organization)
        .execute(&pool)
        .await?;
        let denied = local.get(&format!("Users/{resource}")).await?;
        ensure!(denied.status() == StatusCode::UNAUTHORIZED);
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let now = Instant::now();
    server.request_shutdown(HttpShutdownBudget::new(
        now + Duration::from_secs(5),
        now + Duration::from_secs(6),
    )?);
    ensure!(!server.join().await?.forced, "forced HTTP shutdown");
    pool.close().await;
    result
}

async fn evidence(pool: &PgPool, org: Uuid) -> Result<()> {
    let (receipts, publications, blocked, associated): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM work_connect_scim_requests WHERE organization_id=$1),
                (SELECT count(*) FROM work_connect_publication_intents WHERE organization_id=$1),
                (SELECT count(*) FROM work_connect_resources WHERE organization_id=$1 AND block IS NOT NULL),
                (SELECT count(*) FROM work_connect_resources WHERE organization_id=$1 AND confirmed)",
    ).bind(org).fetch_one(pool).await?;
    ensure!(
        receipts == 8 && publications == receipts + 1 && blocked == 1 && associated == 0,
        "publication, withdrawal or association mismatch"
    );
    Ok(())
}

struct Wire<'a> {
    client: &'a Client,
    base: &'a str,
    token: &'a str,
}

impl Wire<'_> {
    async fn get(&self, path: &str) -> Result<Response> {
        Ok(self
            .client
            .get(format!("{}/{path}", self.base))
            .bearer_auth(self.token)
            .send()
            .await?)
    }

    async fn write(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        key: Uuid,
        etag: Option<&str>,
    ) -> Result<Response> {
        let body = (!body.is_null()).then(|| body.to_string());
        self.write_encoded(method, path, body, key, etag).await
    }

    async fn write_encoded(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
        key: Uuid,
        etag: Option<&str>,
    ) -> Result<Response> {
        let mut request = self
            .client
            .request(method, format!("{}/{path}", self.base))
            .bearer_auth(self.token)
            .header("Idempotency-Key", key.to_string());
        if let Some(tag) = etag {
            request = request.header(header::IF_MATCH, tag);
        }
        if let Some(body) = body {
            request = request
                .header(header::CONTENT_TYPE, "application/scim+json")
                .body(body);
        }
        let response = request.send().await?;
        ensure!(response
            .headers()
            .get(header::CACHE_CONTROL)
            .is_some_and(|v| v == "no-store"));
        Ok(response)
    }

    async fn identity(&self, foreign: &Wire<'_>) -> Result<Uuid> {
        let op = Uuid::new_v4();
        let person =
            json!({"schemas":[USER], "userName":"casey", "active":true, "externalId":"shared"});
        let path = "Users";
        let (a, b) = tokio::try_join!(
            self.write(Method::POST, path, &person, op, None),
            self.write(Method::POST, path, &person, op, None),
        )?;
        let (winner, repeat) = if a.status() == StatusCode::CREATED {
            (a, b)
        } else {
            (b, a)
        };
        ensure!(winner.status() == StatusCode::CREATED && repeat.status() == StatusCode::OK);
        let (created, etag) = resource(winner).await?;
        let id = Uuid::parse_str(created["id"].as_str().context("missing ID")?)?;
        ensure!(resource(repeat).await?.0 == created);
        let path = format!("Users/{id}");
        ensure!(foreign.get(&path).await?.status() == StatusCode::NOT_FOUND);
        let other = foreign
            .write(Method::POST, "Users", &person, op, None)
            .await?;
        ensure!(
            other.status() == StatusCode::CREATED
                && resource(other).await?.0["id"] != created["id"]
        );
        let rename = json!({"schemas":[USER],"userName":"renamed","active":true});
        let conflict = self.write(Method::POST, "Users", &rename, op, None).await?;
        ensure!(conflict.status() == StatusCode::CONFLICT);
        let update = self
            .write(Method::PUT, &path, &rename, Uuid::new_v4(), Some(&etag))
            .await?;
        let (updated, new_tag) = resource(update).await?;
        ensure!(
            updated["id"] == created["id"] && updated["userName"] == "renamed" && etag != new_tag
        );
        let stale = self
            .write(Method::PUT, &path, &person, Uuid::new_v4(), Some(&etag))
            .await?;
        ensure!(stale.status() == StatusCode::PRECONDITION_FAILED);
        let invalid_rename = json!({"schemas":[PATCH],"Operations":[
            {"op":"replace","path":"userName","value":""},
            {"op":"replace","path":"userName","value":"apparently-valid"}
        ]});
        let rejected = self
            .write(
                Method::PATCH,
                &path,
                &invalid_rename,
                Uuid::new_v4(),
                Some(&new_tag),
            )
            .await?;
        ensure!(rejected.status() == StatusCode::BAD_REQUEST);
        let (unchanged, version) = resource(self.get(&path).await?).await?;
        ensure!(unchanged == updated && version == new_tag);
        Ok(id)
    }

    async fn membership(&self, id: &Uuid) -> Result<()> {
        let group = json!({"schemas":[GROUP],"displayName":"Research","members":[{"value":id}]});
        let response = self
            .write(Method::POST, "Groups", &group, Uuid::new_v4(), None)
            .await?;
        ensure!(response.status() == StatusCode::CREATED);
        let (original, etag) = resource(response).await?;
        let path = format!("Groups/{}", original["id"].as_str().context("group ID")?);
        let bad = json!({"schemas":[PATCH],"Operations":[
            {"op":"replace","path":"displayName","value":"Hidden"},
            {"op":"add","path":"members","value":[{"value":Uuid::new_v4()}]}]});
        let failed = self
            .write(Method::PATCH, &path, &bad, Uuid::new_v4(), Some(&etag))
            .await?;
        ensure!(failed.status() == StatusCode::BAD_REQUEST);
        ensure!(resource(self.get(&path).await?).await?.0 == original);
        let remove = json!({"schemas":[PATCH],"Operations":[
            {"op":"remove","path":format!("members[value eq \"{id}\"]")}]});
        // Keep one valid group mutation and vary only legal JSON whitespace.
        let mut bounded = remove.to_string();
        let padding = (64_usize * 1024)
            .checked_sub(bounded.len())
            .context("SCIM fixture exceeds the request budget")?;
        bounded.extend(std::iter::repeat_n(' ', padding));
        ensure!(bounded.len() == 64 * 1024);
        let oversized = self
            .write_encoded(
                Method::PATCH,
                &path,
                Some(format!("{bounded} ")),
                Uuid::new_v4(),
                Some(&etag),
            )
            .await?;
        ensure!(oversized.status() == StatusCode::BAD_REQUEST);
        ensure!(resource(self.get(&path).await?).await?.0 == original);
        let updated = self
            .write_encoded(
                Method::PATCH,
                &path,
                Some(bounded),
                Uuid::new_v4(),
                Some(&etag),
            )
            .await?;
        let (empty, latest) = resource(updated).await?;
        ensure!(empty["members"] == json!([]));
        let deleted = self
            .write(
                Method::DELETE,
                &path,
                &Value::Null,
                Uuid::new_v4(),
                Some(&latest),
            )
            .await?;
        ensure!(deleted.status() == StatusCode::NO_CONTENT);
        ensure!(self.get(&path).await?.status() == StatusCode::NOT_FOUND);
        Ok(())
    }

    async fn withdraw(
        &self,
        id: &Uuid,
        control: &DirectoryControl,
        scope: Scope,
        pool: &PgPool,
    ) -> Result<()> {
        let path = format!("Users/{id}");
        let (_, tag) = resource(self.get(&path).await?).await?;
        let update = |active| {
            json!({"schemas":[PATCH],"Operations":[
            {"op":"replace","path":"active","value":active}]})
        };
        let inactive = self
            .write(
                Method::PATCH,
                &path,
                &update(false),
                Uuid::new_v4(),
                Some(&tag),
            )
            .await?;
        let (person, tag) = resource(inactive).await?;
        ensure!(person["active"] == false);
        let key: Uuid = sqlx::query_scalar(
            "SELECT resource_id FROM work_connect_resources WHERE organization_id=$1 AND scim_id=$2 AND block IS NOT NULL",
        ).bind(scope.organization).bind(id.to_string()).fetch_one(pool).await?;
        let actor = Uuid::new_v4();
        ensure!(matches!(
            control.execute(request(scope, review(actor, key))).await,
            Err(Reason::Conflict)
        ));
        let active = self
            .write(
                Method::PATCH,
                &path,
                &update(true),
                Uuid::new_v4(),
                Some(&tag),
            )
            .await?;
        let (person, tag) = resource(active).await?;
        ensure!(person["active"] == true);
        verify_recovery(control, scope, actor, key).await?;
        let (_, updated) = resource(self.get(&path).await?).await?;
        ensure!(tag != updated);
        let stale = self
            .write(
                Method::DELETE,
                &path,
                &Value::Null,
                Uuid::new_v4(),
                Some(&tag),
            )
            .await?;
        ensure!(stale.status() == StatusCode::PRECONDITION_FAILED);
        let op = Uuid::new_v4();
        for _ in 0..2 {
            let deleted = self
                .write(Method::DELETE, &path, &Value::Null, op, Some(&updated))
                .await?;
            ensure!(deleted.status() == StatusCode::NO_CONTENT);
        }
        ensure!(self.get(&path).await?.status() == StatusCode::NOT_FOUND);
        Ok(())
    }
}

fn reviewer(subject: Uuid) -> Reviewer {
    Reviewer {
        issuer: "https://iam.example".into(),
        subject,
        person: None,
    }
}

fn review(actor: Uuid, person: Uuid) -> Action {
    Action::Review {
        reviewer: reviewer(actor),
        proposal: Proposal::Recovery { person },
    }
}

async fn verify_recovery(
    control: &DirectoryControl,
    scope: Scope,
    actor: Uuid,
    key: Uuid,
) -> Result<()> {
    let call = |action| control.execute(request(scope, action));
    let check = || Action::Access {
        subject_digest: None,
        prior: Some(key),
        target: None,
    };
    let blocked = call(check())
        .await
        .map_err(|why| anyhow!("blocked: {why:?}"))?;
    ensure!(blocked
        .person
        .is_some_and(|p| p.blocked && p.active && p.groups.is_empty()));
    let pending = call(review(actor, key))
        .await
        .map_err(|why| anyhow!("review: {why:?}"))?;
    let preview = pending.preview.context("missing review")?;
    ensure!(preview.affected == 1 && preview.revision == 7);
    let approve = |subject, permit| Action::Approve {
        reviewer: reviewer(subject),
        review_id: preview.id,
        permit,
    };
    let retired = Uuid::new_v4();
    let unused = call(Action::Retire { permit: retired })
        .await
        .map_err(|why| anyhow!("retire: {why:?}"))?;
    ensure!(unused.applied.is_none() && unused.permit == Some(retired));
    ensure!(matches!(
        call(approve(actor, retired)).await,
        Err(Reason::Conflict)
    ));
    let permit = Uuid::new_v4();
    ensure!(matches!(
        call(approve(Uuid::new_v4(), permit)).await,
        Err(Reason::Conflict)
    ));
    let mut withdrawn = reviewer(actor);
    withdrawn.person = Some(key);
    ensure!(matches!(
        call(Action::Approve {
            reviewer: withdrawn,
            review_id: preview.id,
            permit
        })
        .await,
        Err(Reason::Denied)
    ));
    for action in [
        approve(actor, permit),
        approve(actor, permit),
        Action::Retire { permit },
    ] {
        let receipt = call(action)
            .await
            .map_err(|why| anyhow!("acknowledgement: {why:?}"))?;
        ensure!(receipt.applied == Some(8) && receipt.permit == Some(permit));
    }
    let restored = call(check())
        .await
        .map_err(|why| anyhow!("restored: {why:?}"))?;
    ensure!(restored
        .person
        .is_some_and(|p| !p.blocked && !p.matched && p.groups.is_empty()));
    ensure!(matches!(
        call(approve(actor, Uuid::new_v4())).await,
        Err(Reason::Conflict)
    ));
    Ok(())
}

async fn resource(response: Response) -> Result<(Value, String)> {
    ensure!(
        response.status().is_success(),
        "SCIM status {}",
        response.status()
    );
    let tag = response
        .headers()
        .get(header::ETAG)
        .context("ETag")?
        .to_str()?
        .to_owned();
    let location = response
        .headers()
        .get(header::LOCATION)
        .context("Location")?
        .to_str()?
        .to_owned();
    let value: Value = response.json().await?;
    ensure!(value["meta"]["version"] == tag && value["meta"]["location"] == location);
    Ok((value, tag))
}
