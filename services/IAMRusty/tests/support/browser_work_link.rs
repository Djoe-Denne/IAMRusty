//! IAM writer-only evidence: established browser proofs, explicit confirmation
//! and the absence of a retained credential. No upstream network claim.
use super::{
    bind_selected_provider, link_authentication, seed_session_named, snapshot, Witness, ORIGIN,
};
use anyhow::{ensure, Context as _};
use iam_application::usecase::work_connection::WorkConnectionCatalogue;
use iam_configuration::{
    AppConfig, IdpConnectorConfig, WorkConnectionConfig, WorkConnectionVersion, WorkProtocol,
};
use iam_domain::{
    entity::work_connection::{Administration, Fact, Operation},
    port::{
        browser_link::{BrowserLinkError, BrowserLinkStore, WorkLinkStage},
        browser_session::{BrowserOperation, EnterpriseSelection},
        repository::work_connection::{Mutation, WorkConnectionRepository},
    },
};
use iam_infra::repository::SeaOrmWorkConnectionRepository;
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use std::sync::Arc;
use uuid::Uuid;

fn catalogue() -> anyhow::Result<(Arc<WorkConnectionCatalogue>, Uuid, Uuid)> {
    let mut config = AppConfig::default();
    config.jwt.public_base_url = ORIGIN.into();
    let org = Uuid::new_v4();
    let connection_id = Uuid::new_v4();
    config.idp.connectors = vec![IdpConnectorConfig {
        id: "research".into(),
        base_url: "https://connect.example/oauth-connect/research".into(),
        hmac_secret: Uuid::new_v4().simple().to_string(),
        pkce_supported: true,
        redirect_uris: ["callback", "test-callback"]
            .map(|p| format!("{ORIGIN}/iam/api/auth/research/{p}"))
            .into(),
    }];
    config.work_connections = vec![WorkConnectionConfig {
        organization_id: org,
        registration_id: Uuid::new_v4(),
        connection_id,
        authority_id: Uuid::new_v4(),
        slug: "research".into(),
        issuer: "https://work.example/work-connect/research".into(),
        namespace: "directory-a".into(),
        client_id: "research".into(),
        protocol: WorkProtocol::Ldap,
        default_version: 1,
        versions: vec![WorkConnectionVersion {
            version: 1,
            approved_fingerprint: [1; 32],
            deployed_fingerprint: [1; 32],
        }],
    }];
    Ok((
        Arc::new(WorkConnectionCatalogue::from_config(&config)?),
        org,
        connection_id,
    ))
}

async fn configure(
    witness: &Witness,
    catalogue: &WorkConnectionCatalogue,
    org: Uuid,
    connection_id: Uuid,
) -> anyhow::Result<EnterpriseSelection> {
    let (slot, _) = catalogue.browser_slot(org, connection_id)?;
    let principal = PrincipalRef::new(ORIGIN, Uuid::new_v4())
        .map_err(|_| anyhow::anyhow!("invalid test principal"))?;
    let authorization = Administration::Current {
        organization_id: org,
        principal: &principal,
    };
    let writer = SeaOrmWorkConnectionRepository::new(witness.writer.clone());
    let apply = |expected_version, change| {
        writer.apply(
            slot,
            authorization,
            Operation {
                id: Uuid::new_v4(),
                correlation_id: Uuid::new_v4(),
                expected_version,
            },
            change,
        )
    };
    apply(None, Mutation::Create { label: "Research" }).await?;
    let test = apply(Some(1), Mutation::Test { revision: 1 }).await?;
    let Fact::TestStarted { test_id, .. } = test.audit.fact else {
        anyhow::bail!("missing Test ID")
    };
    // The test arrangement only supplies a prior connection verification.
    witness
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO iam_work_connection_test_results(test_id, passed) VALUES ($1, true)",
            [test_id.into()],
        ))
        .await?;
    apply(Some(2), Mutation::Finish { test_id }).await?;
    apply(Some(3), Mutation::Enable { revision: 1 }).await?;
    let entry_digest = rand::random::<[u8; 32]>();
    ensure!(
        writer
            .issue_entry_reference(
                authorization,
                org,
                Uuid::new_v4(),
                entry_digest,
                chrono::Utc::now().timestamp() + 300,
            )
            .await?
    );
    Ok(EnterpriseSelection {
        connection_id,
        entry_digest,
    })
}

pub(super) async fn exercise(mut witness: Witness) -> anyhow::Result<()> {
    let (catalogue, org, connection_id) = catalogue()?;
    let selection = configure(&witness, &catalogue, org, connection_id).await?;
    witness.store = witness.store.with_work_connections(catalogue);
    let session = seed_session_named(&witness, false, "enterprise").await?;
    let before = snapshot(&witness.writer, session.owner).await?;
    let proof = |op| {
        witness
            .signer
            .proof(&witness.key, &session.reference, 0, op)
    };
    let reference = &session.reference;
    let policy = Some(witness.policy);
    let (start, provider) = witness
        .store
        .start_work_link(
            reference,
            &proof(BrowserOperation::EnterpriseLinkStart),
            selection,
            policy,
        )
        .await?;
    let (consumed, hash) = bind_selected_provider(&witness, &session, &start, provider).await?;
    witness
        .store
        .check_work_link(reference, &consumed, hash, policy)
        .await?;
    let mut authentication =
        link_authentication("synthetic-stable-subject", "ignored@example.invalid");
    authentication.profile.email = None;
    witness
        .store
        .prepare_link(reference, &consumed, hash, authentication, policy)
        .await?;
    let preview = witness
        .store
        .finish_work_link(
            reference,
            &proof(BrowserOperation::EnterpriseLinkComplete),
            hash,
            WorkLinkStage::Preview,
            policy,
        )
        .await?;
    ensure!(preview.connection_id == selection.connection_id);
    ensure!(preview.label == "Research");
    let wrong = witness
        .store
        .finish_work_link(
            reference,
            &proof(BrowserOperation::EnterpriseLinkConfirm),
            hash,
            WorkLinkStage::Confirm {
                attempt_id: Uuid::new_v4(),
            },
            policy,
        )
        .await;
    ensure!(matches!(wrong, Err(BrowserLinkError::FlowUnavailable)));
    ensure!(
        snapshot(&witness.writer, session.owner).await? == before,
        "preview or wrong-attempt confirmation changed the account"
    );
    witness
        .store
        .finish_work_link(
            reference,
            &proof(BrowserOperation::EnterpriseLinkConfirm),
            hash,
            WorkLinkStage::Confirm {
                attempt_id: preview.attempt_id,
            },
            policy,
        )
        .await?;
    let linked = witness
        .writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS n FROM provider_tokens
          WHERE user_id=$1 AND work_connection_id=$2 AND provider='research'
            AND provider_user_id='synthetic-stable-subject'
            AND access_token IS NULL AND refresh_token IS NULL AND expires_in IS NULL",
            [session.owner.into(), selection.connection_id.into()],
        ))
        .await?
        .context("missing work link count")?;
    ensure!(
        linked.try_get::<i64>("", "n")? == 1,
        "expected exactly one identity-only link"
    );
    ensure!(
        snapshot(&witness.writer, session.owner).await?.0 == before.0,
        "protected account changed"
    );
    Ok(())
}
