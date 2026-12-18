//! Composed IAM Test and Link with a real writer and only the outgoing
//! `OAuthConnect` v2 HTTP collaborator isolated. No LDAP or Hive admission claim.
use super::{
    link_authentication, response_json, snapshot, BrowserOperation, LinkBrowser,
    WorkAdministration, OAUTH, ORIGIN, SESSION,
};
use crate::fixtures::idp_connect::service::IdpConnectMockService;
use anyhow::{ensure, Context as _};
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use iam_application::{
    command::work_connection::administration::{AdministrationError, WorkReply, WorkRequest},
    usecase::work_connection::WorkConnectionFact,
};
use iam_domain::entity::work_connection::TestOutcome;
use rustycog::permission::PrincipalRef;
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "enterprise_signup_http.rs"]
mod signup;

struct Operator {
    capability: WorkAdministration,
    actor: PrincipalRef,
    organization: Uuid,
    connection: Uuid,
}

impl Operator {
    async fn preview(&self, browser: &mut LinkBrowser<'_>) -> anyhow::Result<(Uuid, Value)> {
        let reference_id = Uuid::new_v4();
        let WorkReply::Reference {
            entry: Some(entry), ..
        } = self
            .call(WorkRequest::IssueReference {
                reference_id,
                expires_at: chrono::Utc::now().timestamp() + 300,
            })
            .await?
        else {
            anyhow::bail!("missing organization entry")
        };
        round_trip(
            browser,
            BrowserOperation::EnterpriseLinkStart,
            json!({"connection_id":self.connection,"entry":entry}),
            false,
        )
        .await?;
        let preview = response_json(
            browser
                .operation(BrowserOperation::EnterpriseLinkComplete)
                .await?,
            StatusCode::OK,
        )
        .await?;
        ensure!(preview["label"] == "Orion" && preview["state"] == "link_confirmation_required");
        Ok((reference_id, json!({"attempt_id":preview["attempt_id"]})))
    }

    async fn retire(&self) -> anyhow::Result<()> {
        let connection_id = self.connection;
        let WorkReply::Detail(live) = self.call(WorkRequest::Get { connection_id }).await? else {
            anyhow::bail!("missing active policy")
        };
        let version = live.connection.version;
        ensure!(live.connection.active_revision == Some(1));
        self.call(WorkRequest::Draft {
            operation_id: Uuid::new_v4(),
            connection_id,
            expected_version: version,
            configuration_version: 1,
            label: "Candidate".into(),
        })
        .await?;
        let stale = self
            .capability
            .execute(
                self.organization,
                &self.actor,
                Uuid::new_v4(),
                WorkRequest::Revoke {
                    operation_id: Uuid::new_v4(),
                    connection_id,
                    expected_version: version,
                },
            )
            .await;
        ensure!(matches!(stale, Err(AdministrationError::Conflict)));
        self.call(WorkRequest::Rollback {
            operation_id: Uuid::new_v4(),
            connection_id,
            expected_version: version + 1,
            revision: 1,
        })
        .await?;
        let WorkReply::Detail(rolled) = self.call(WorkRequest::Get { connection_id }).await? else {
            anyhow::bail!("missing rolled-back policy")
        };
        ensure!(
            rolled.connection.label == "Orion"
                && rolled.connection.revision == 3
                && rolled.connection.active_revision == Some(1),
            "rollback must stage a new draft"
        );
        self.call(WorkRequest::Suspend {
            operation_id: Uuid::new_v4(),
            connection_id,
            expected_version: version + 2,
        })
        .await?;
        self.call(WorkRequest::Revoke {
            operation_id: Uuid::new_v4(),
            connection_id,
            expected_version: version + 3,
        })
        .await?;
        let WorkReply::Detail(retired) = self.call(WorkRequest::Get { connection_id }).await?
        else {
            anyhow::bail!("missing retired policy")
        };
        ensure!(
            retired.connection.active_revision.is_none()
                && retired.connection.generation > live.connection.generation
        );
        Ok(())
    }

    async fn create(&self) -> anyhow::Result<()> {
        let WorkReply::List(list) = self.call(WorkRequest::List).await? else {
            anyhow::bail!("missing registration list")
        };
        let registration_id = list
            .registrations
            .first()
            .context("missing approved registration")?
            .registration_id;
        let operation_id = Uuid::new_v4();
        self.call(WorkRequest::Create {
            registration_id,
            operation_id,
            label: "Orion".into(),
        })
        .await?;
        let WorkReply::Receipt(receipt) = self.call(WorkRequest::Receipt { operation_id }).await?
        else {
            anyhow::bail!("missing creation receipt")
        };
        ensure!(receipt.connection_id == self.connection && receipt.version == 1);
        Ok(())
    }

    async fn call(&self, request: WorkRequest) -> anyhow::Result<WorkReply> {
        self.capability
            .execute(self.organization, &self.actor, Uuid::new_v4(), request)
            .await
            .map_err(|_| anyhow::anyhow!("IAM administration refused"))
    }

    async fn test(
        &self,
        browser: &mut LinkBrowser<'_>,
        expected_version: u64,
        cancel: bool,
    ) -> anyhow::Result<()> {
        let connection_id = self.connection;
        let WorkReply::Receipt(start) = self
            .call(WorkRequest::Test {
                operation_id: Uuid::new_v4(),
                connection_id,
                expected_version,
                revision: 1,
            })
            .await?
        else {
            anyhow::bail!("missing Test receipt")
        };
        let WorkConnectionFact::TestStarted { test_id, .. } = start.fact else {
            anyhow::bail!("missing pending Test")
        };
        round_trip(
            browser,
            BrowserOperation::EnterpriseTestStart,
            json!({"test_id":test_id}),
            cancel,
        )
        .await?;
        let WorkReply::Receipt(end) = self
            .call(WorkRequest::Finish {
                operation_id: Uuid::new_v4(),
                connection_id,
                expected_version: start.version,
                test_id,
            })
            .await?
        else {
            anyhow::bail!("missing Finish receipt")
        };
        let expected = if cancel {
            TestOutcome::Failed
        } else {
            TestOutcome::Passed
        };
        ensure!(
            matches!(end.fact, WorkConnectionFact::TestFinished { outcome } if outcome == expected)
        );
        let enabled = self
            .capability
            .execute(
                self.organization,
                &self.actor,
                Uuid::new_v4(),
                WorkRequest::Enable {
                    operation_id: Uuid::new_v4(),
                    connection_id,
                    expected_version: end.version,
                    revision: 1,
                },
            )
            .await;
        if cancel {
            ensure!(matches!(enabled, Err(AdministrationError::Conflict)));
        } else {
            ensure!(
                matches!(enabled, Ok(WorkReply::Receipt(receipt)) if receipt.fact == WorkConnectionFact::Enabled)
            );
        }
        Ok(())
    }
}

async fn round_trip(
    browser: &mut LinkBrowser<'_>,
    operation: BrowserOperation,
    payload: Value,
    cancel: bool,
) -> anyhow::Result<()> {
    let response = browser.post(operation, payload).await?;
    if let Some(value) = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next())
        .find(|cookie| cookie.starts_with(&format!("{OAUTH}=")))
    {
        browser.oauth_cookie = Some(value.to_owned());
    }
    let body = response_json(response, StatusCode::OK).await?;
    let url = url::Url::parse(
        body["authorization_url"]
            .as_str()
            .context("missing authorization URL")?,
    )?;
    ensure!(url.origin().ascii_serialization() == "https://work.example");
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .context("missing state")?
        .1;
    let (action, wrong, destination) = if operation == BrowserOperation::EnterpriseTestStart {
        (
            "test-callback",
            "callback",
            "/work-connections/test/complete",
        )
    } else {
        ("callback", "test-callback", "/account/settings?link=work")
    };
    let expected = format!("{ORIGIN}/iam/api/auth/orion/{action}");
    ensure!(url
        .query_pairs()
        .any(|(key, value)| key == "redirect_uri" && value == expected));
    let cookie = format!(
        "{SESSION}={}; {}",
        browser.session.reference,
        browser
            .oauth_cookie
            .as_deref()
            .context("no OAuth binding")?
    );
    let callback = |path: &str| {
        let mut uri = url::Url::parse(&format!("{ORIGIN}/iam/api/auth/orion/{path}"))?;
        uri.query_pairs_mut().append_pair("state", &state);
        if cancel {
            uri.query_pairs_mut().append_pair("error", "access_denied");
        } else {
            uri.query_pairs_mut().append_pair("code", "fixture-work");
        }
        Ok::<_, anyhow::Error>(
            Request::get(&uri[url::Position::BeforePath..])
                .header(header::COOKIE, &cookie)
                .body(Body::empty())?,
        )
    };
    ensure!(
        browser
            .send(callback(wrong)?)
            .await?
            .status()
            .is_client_error(),
        "wrong intent accepted"
    );
    let response = browser.send(callback(action)?).await?;
    ensure!(
        response.status() == StatusCode::SEE_OTHER,
        "work callback status {}",
        response.status()
    );
    ensure!(response
        .headers()
        .get(header::LOCATION)
        .is_some_and(|v| v == destination));
    ensure!(!response.headers().contains_key(header::SET_COOKIE));
    ensure!(
        browser
            .send(callback(action)?)
            .await?
            .status()
            .is_client_error(),
        "callback replay accepted"
    );
    Ok(())
}

pub(super) async fn exercise(
    mut browser: LinkBrowser<'_>,
    idp: &IdpConnectMockService,
    capability: WorkAdministration,
    organization: Uuid,
    connection: Uuid,
) -> anyhow::Result<()> {
    idp.reset().await;
    let mut authentication = link_authentication("orion-work-subject", "ignored@example.invalid");
    authentication.profile.email = None;
    idp.mock_authorize_browser_work("orion").await;
    idp.mock_complete_success("orion", authentication.tokens, authentication.profile)
        .await;
    let owner = browser.session.owner;
    let before = snapshot(&browser.witness.writer, owner).await?;
    let operator = Operator {
        capability,
        actor: PrincipalRef::new(format!("{ORIGIN}/iam"), owner)
            .map_err(|_| anyhow::anyhow!("invalid fixture actor"))?,
        organization,
        connection,
    };
    operator.create().await?;
    operator.test(&mut browser, 1, true).await?;
    ensure!(
        idp.endpoint_counts().await == [1, 0, 0, 0, 0],
        "cancelled Test exchanged a code"
    );
    operator.test(&mut browser, 3, false).await?;
    ensure!(
        idp.endpoint_counts().await == [2, 1, 0, 0, 0],
        "Test exchange count"
    );
    ensure!(
        snapshot(&browser.witness.writer, owner).await? == before,
        "Test mutated the account"
    );
    let (reference_id, first) = operator.preview(&mut browser).await?;
    operator
        .call(WorkRequest::RevokeReference { reference_id })
        .await?;
    let refused = response_json(
        browser
            .post(BrowserOperation::EnterpriseLinkConfirm, first)
            .await?,
        StatusCode::CONFLICT,
    )
    .await?;
    ensure!(refused["error"]["code"] == "flow_unavailable");
    let (_, cancelled) = operator.preview(&mut browser).await?;
    let discard = browser
        .post(BrowserOperation::EnterpriseLinkCancel, cancelled.clone())
        .await?;
    ensure!(discard.status() == StatusCode::NO_CONTENT);
    let stale = browser
        .post(BrowserOperation::EnterpriseLinkConfirm, cancelled.clone())
        .await?;
    ensure!(
        stale.status() == StatusCode::CONFLICT,
        "cancelled preview could still be committed"
    );
    let (_, confirm) = operator.preview(&mut browser).await?;
    let stale_cancel = browser
        .post(BrowserOperation::EnterpriseLinkCancel, cancelled)
        .await?;
    ensure!(
        stale_cancel.status() == StatusCode::CONFLICT,
        "stale cancellation accepted"
    );
    ensure!(
        snapshot(&browser.witness.writer, owner).await? == before,
        "preview changed the account"
    );
    let result = response_json(
        browser
            .post(BrowserOperation::EnterpriseLinkConfirm, confirm)
            .await?,
        StatusCode::OK,
    )
    .await?;
    ensure!(result["state"] == "linked" && result["connection_id"] == connection.to_string());
    let after = snapshot(&browser.witness.writer, owner).await?;
    ensure!(
        after.0 == before.0 && after.1 != before.1,
        "Link must change only the methods"
    );
    ensure!(idp.endpoint_counts().await == [5, 4, 0, 0, 0]);
    operator.retire().await?;
    ensure!(
        snapshot(&browser.witness.writer, owner).await? == after,
        "retiring a connection must not revoke a committed account session or relink a subject"
    );
    Ok(())
}
