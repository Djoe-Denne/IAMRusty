//! IAM writer-only evidence: established browser proofs, explicit confirmation
//! and the absence of a retained credential. No upstream network claim.
use super::{
    bind_selected_provider, link_authentication, seed_session_named, snapshot, Session, Witness,
    ORIGIN,
};
use anyhow::{ensure, Context as _};
use iam_application::usecase::work_connection::WorkConnectionCatalogue;
use iam_configuration::{
    AppConfig, IdpConnectorConfig, WorkConnectionConfig, WorkConnectionVersion, WorkProtocol,
};
use iam_domain::{
    entity::{
        oauth_transaction::{
            hash_oauth_bytes, BeginOAuthTransaction, ConsumeOAuthTransaction,
            ConsumedOAuthTransaction, OAuthOperation, OAuthTransaction,
        },
        work_connection::{Administration, Fact, Operation, TestOutcome},
    },
    port::{
        browser_link::{BrowserLinkError, BrowserLinkStore, WorkLinkStage},
        browser_session::{BrowserOperation, EnterpriseSelection},
        repository::work_connection::{Mutation, WorkConnectionRepository},
    },
};
use iam_infra::repository::{
    SeaOrmOAuthTransactionWriteRepository, SeaOrmWorkConnectionRepository,
};
use rustycog::permission::PrincipalRef;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn register(config: &mut AppConfig, slug: &str) -> (Uuid, Uuid) {
    let org = Uuid::new_v4();
    let connection_id = Uuid::new_v4();
    config.idp.connectors.push(IdpConnectorConfig {
        id: slug.into(),
        base_url: format!("https://connect.example/oauth-connect/{slug}"),
        hmac_secret: crate::fixtures::idp_connect::resources::TEST_HMAC_SECRET.into(),
        pkce_supported: true,
        redirect_uris: ["callback", "test-callback"]
            .map(|p| format!("{ORIGIN}/iam/api/auth/{slug}/{p}"))
            .into(),
    });
    config.work_connections = vec![WorkConnectionConfig {
        organization_id: org,
        registration_id: Uuid::new_v4(),
        connection_id,
        authority_id: Uuid::new_v4(),
        slug: slug.into(),
        issuer: format!("https://work.example/work-connect/{slug}"),
        namespace: "directory-a".into(),
        client_id: slug.into(),
        protocol: WorkProtocol::Ldap,
        default_version: 1,
        versions: vec![WorkConnectionVersion {
            version: 1,
            approved_fingerprint: [1; 32],
            deployed_fingerprint: [1; 32],
        }],
    }];
    (org, connection_id)
}

fn catalogue() -> anyhow::Result<(Arc<WorkConnectionCatalogue>, Uuid, Uuid)> {
    let mut config = AppConfig::default();
    config.jwt.public_base_url = ORIGIN.into();
    config.idp.connectors.clear();
    let (org, connection_id) = register(&mut config, "research");
    Ok((
        Arc::new(WorkConnectionCatalogue::from_config(&config)?),
        org,
        connection_id,
    ))
}

async fn configure(
    witness: &Witness,
    admin: &Session,
    catalogue: &WorkConnectionCatalogue,
    org: Uuid,
    connection_id: Uuid,
) -> anyhow::Result<EnterpriseSelection> {
    let (slot, _) = catalogue.browser_slot(org, connection_id)?;
    let principal = PrincipalRef::new(ORIGIN, admin.owner)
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
    let before = snapshot(&witness.writer, admin.owner).await?;
    Box::pin(verify_candidate(witness, admin, test_id)).await?;
    ensure!(
        snapshot(&witness.writer, admin.owner).await? == before,
        "Test changed the account, its methods or its sessions"
    );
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

async fn verify_candidate(witness: &Witness, admin: &Session, test_id: Uuid) -> anyhow::Result<()> {
    let other = seed_session_named(witness, false, "otheradmin").await?;
    let policy = Some(witness.policy);
    let proof = |session: &Session| {
        witness.signer.proof(
            &witness.key,
            &session.reference,
            0,
            BrowserOperation::EnterpriseTestStart,
        )
    };
    let denied = witness
        .store
        .start_work_test(&other.reference, &proof(&other), test_id, policy)
        .await;
    ensure!(matches!(denied, Err(BrowserLinkError::FlowUnavailable)));
    let start = witness
        .store
        .start_work_test(&admin.reference, &proof(admin), test_id, policy)
        .await?;
    let repository = SeaOrmOAuthTransactionWriteRepository::new(witness.writer.clone());
    let input = ConsumeOAuthTransaction {
        nonce_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        state_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        browser_nonce_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        provider: start.provider,
        operation: OAuthOperation::Test { test_id },
        redirect_uri: format!("{ORIGIN}/iam/api/auth/research/test-callback"),
        expires_at: start.expires_at,
    };
    OAuthTransaction::begin(
        &repository,
        BeginOAuthTransaction {
            nonce_hash: input.nonce_hash,
            state_hash: input.state_hash,
            browser_nonce_hash: input.browser_nonce_hash,
            browser_flow_hash: Some(start.binding),
            provider: input.provider.clone(),
            operation: input.operation.clone(),
            redirect_uri: input.redirect_uri.clone(),
            expires_at: input.expires_at,
            pkce_required: true,
        },
    )
    .await?;
    let mut wrong = input.clone();
    wrong.redirect_uri = format!("{ORIGIN}/iam/api/auth/research/callback");
    ensure!(ConsumedOAuthTransaction::consume(&repository, wrong)
        .await
        .is_err());
    let consumed = ConsumedOAuthTransaction::consume(&repository, input.clone()).await?;
    ensure!(ConsumedOAuthTransaction::consume(&repository, input)
        .await
        .is_err());
    let denied = witness
        .store
        .work_test_callback(&other.reference, &consumed, None, policy)
        .await;
    ensure!(matches!(denied, Err(BrowserLinkError::FlowUnavailable)));
    witness
        .store
        .work_test_callback(&admin.reference, &consumed, None, policy)
        .await?;
    // Writer boundary only: supply a verified provider outcome, never a database result.
    witness
        .store
        .work_test_callback(
            &admin.reference,
            &consumed,
            Some(TestOutcome::Passed),
            policy,
        )
        .await?;
    let replay = witness
        .store
        .work_test_callback(
            &admin.reference,
            &consumed,
            Some(TestOutcome::Failed),
            policy,
        )
        .await;
    ensure!(matches!(replay, Err(BrowserLinkError::FlowUnavailable)));
    Ok(())
}

pub(super) async fn exercise(mut witness: Witness) -> anyhow::Result<()> {
    let (catalogue, org, connection_id) = catalogue()?;
    witness.store = witness.store.with_work_connections(catalogue.clone());
    let admin = seed_session_named(&witness, false, "workadmin").await?;
    let selection = configure(&witness, &admin, &catalogue, org, connection_id).await?;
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
