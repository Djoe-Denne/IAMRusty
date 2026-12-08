//! STORY-005 adapter witness: real writer and TLS replay ledger, not composed HTTP.
use super::{
    established_lifecycle::{Signer, ORIGIN},
    logical_postgres::LogicalPostgres,
    replay_ledger::{install_if_present, provision_roles},
};
use crate::fixtures::{idp_connect::resources, DbFixtures};
use anyhow::{ensure, Context as _};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use browser_session_proof::challenge::ChallengeKey;
use chrono::{Duration, Utc};
use futures::FutureExt as _;
use iam_domain::{
    entity::{
        oauth_transaction::{
            hash_oauth_bytes, BeginOAuthTransaction, ConsumeOAuthTransaction,
            ConsumedOAuthTransaction, OAuthOperation, OAuthTransaction,
        },
        provider::Provider,
    },
    port::{
        browser_link::{BrowserLinkError, BrowserLinkRecency, BrowserLinkStore},
        browser_session::BrowserOperation,
    },
};
use iam_infra::repository::{
    browser_session::PostgresBrowserSessionStore, totp::SeaOrmTotpStore,
    SeaOrmOAuthTransactionWriteRepository,
};
use iammigration::{Migrator, MigratorTrait};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, DatabaseConnection, Statement};
use sha2::{Digest as _, Sha256};
use std::{num::NonZeroU32, panic::AssertUnwindSafe, sync::Arc};
use uuid::Uuid;

const SECRET: [u8; 32] = [0x73; 32];
const SECONDARY: &str = "secondary-linkwriter@example.invalid";
const SUBJECT: &str = "876543210";

struct Witness {
    writer: Arc<DatabaseConnection>,
    ledger: Arc<DatabaseConnection>,
    store: PostgresBrowserSessionStore,
    signer: Signer,
    key: ChallengeKey,
    policy: BrowserLinkRecency,
}

struct Session {
    owner: Uuid,
    reference: String,
}

async fn witness(pg: &LogicalPostgres, replay_password: &str) -> anyhow::Result<Witness> {
    let writer = pg
        .writer
        .as_ref()
        .context("missing initialized Link writer")?
        .clone();
    let ledger = pg
        .subscriber
        .as_ref()
        .context("missing initialized replay ledger")?
        .clone();
    Migrator::up(writer.as_ref(), None).await?;
    let generation = Uuid::new_v4();
    let totp = Arc::new(SeaOrmTotpStore::new(writer.clone(), None)?);
    let store = PostgresBrowserSessionStore::new(
        writer.clone(),
        ORIGIN.to_owned(),
        ORIGIN.to_owned(),
        totp,
    )
    .with_established_lifecycle(
        &URL_SAFE_NO_PAD.encode(SECRET),
        generation,
        &pg.replay_dsn(replay_password)?,
    )
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(Witness {
        writer,
        ledger,
        store,
        signer: Signer::new(),
        key: ChallengeKey::new(SECRET, *generation.as_bytes()),
        // Explicit fixture policy only; this is not the product recency decision.
        policy: BrowserLinkRecency::new(NonZeroU32::new(600).context("positive fixture policy")?),
    })
}

async fn seed_session(witness: &Witness, stale: bool) -> anyhow::Result<Session> {
    let suffix = if stale { "stale" } else { "recent" };
    seed_session_named(witness, stale, suffix).await
}

async fn seed_session_named(
    witness: &Witness,
    stale: bool,
    suffix: &str,
) -> anyhow::Result<Session> {
    let email = format!("linkwriter-{suffix}@example.invalid");
    let username = format!("linkwriter{suffix}");
    let owner = DbFixtures::create_user_with_email_password(
        &witness.writer,
        &email,
        "LinkWriterFixture1a!",
        Some(&username),
    )
    .await?;
    let reference = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let reference_hash = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let authenticated_at = Utc::now() - Duration::seconds(if stale { 3600 } else { 0 });
    let inserted = witness.writer.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO iam_browser_states \
         (reference_hash,issuer,kind,public_jwk,user_id,auth_epoch,created_at,expires_at,idle_expires_at,guided_existing) \
         VALUES ($1,$2,'session',$3,$4,'0',$5,clock_timestamp()+INTERVAL '12 hours', \
                 clock_timestamp()+INTERVAL '1 hour',false)",
        [reference_hash.into(), ORIGIN.into(), witness.signer.public_jwk.clone().into(),
         owner.id().into(), authenticated_at.into()],
    )).await?;
    ensure!(
        inserted.rows_affected() == 1,
        "fixture must seed one live established session"
    );
    Ok(Session {
        owner: owner.id(),
        reference,
    })
}

async fn snapshot(db: &DatabaseConnection, owner: Uuid) -> anyhow::Result<(String, String)> {
    // Never print these snapshots: they include fixture password/provider values.
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT jsonb_build_object(
          'user',(SELECT to_jsonb(t) FROM users t WHERE id=$1),
          'primary',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                     FROM user_emails t WHERE user_id=$1 AND is_primary),
          'refresh',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                     FROM refresh_tokens t WHERE user_id=$1),
          'sessions',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.reference_hash),'[]'::jsonb)
                      FROM iam_browser_states t WHERE user_id=$1 AND kind='session')
         )::text AS protected,
         jsonb_build_object(
          'emails',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                    FROM user_emails t WHERE user_id=$1),
          'providers',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                       FROM provider_tokens t WHERE user_id=$1)
         )::text AS methods",
            [owner.into()],
        ))
        .await?
        .context("missing Link business snapshot")?;
    Ok((row.try_get("", "protected")?, row.try_get("", "methods")?))
}

async fn bind_callback(
    witness: &Witness,
    session: &Session,
) -> anyhow::Result<(ConsumedOAuthTransaction, [u8; 32])> {
    let proof = witness.signer.proof(
        &witness.key,
        &session.reference,
        0,
        BrowserOperation::GithubLinkStart,
    );
    let start = witness
        .store
        .start_link(&session.reference, &proof, Some(witness.policy))
        .await?;
    ensure!(
        start.user_id == session.owner,
        "START must select the established session owner"
    );
    let repository = SeaOrmOAuthTransactionWriteRepository::new(witness.writer.clone());
    let input = ConsumeOAuthTransaction {
        nonce_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        state_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        browser_nonce_hash: hash_oauth_bytes(Uuid::new_v4().as_bytes()),
        provider: Provider::parse_slug("github")?,
        operation: OAuthOperation::Link {
            user_id: session.owner,
        },
        redirect_uri: format!("{ORIGIN}/iam/api/auth/github/callback"),
        expires_at: (Utc::now() + Duration::minutes(5)).timestamp(),
    };
    OAuthTransaction::begin(
        &repository,
        BeginOAuthTransaction {
            nonce_hash: input.nonce_hash,
            state_hash: input.state_hash,
            browser_nonce_hash: input.browser_nonce_hash,
            browser_flow_hash: None,
            provider: input.provider.clone(),
            operation: input.operation.clone(),
            redirect_uri: input.redirect_uri.clone(),
            expires_at: input.expires_at,
            pkce_required: true,
        },
    )
    .await?;
    witness
        .store
        .bind_link(
            &session.reference,
            &start,
            input.state_hash,
            Some(witness.policy),
        )
        .await?;
    let browser_hash = input.browser_nonce_hash;
    let consumed = ConsumedOAuthTransaction::consume_browser_link(&repository, input).await?;
    Ok((consumed, browser_hash))
}

fn link_authentication(
    subject: &str,
    email: &str,
) -> iam_domain::port::browser_session::ProviderAuthentication {
    let mut profile = resources::github_arthur();
    subject.clone_into(&mut profile.id);
    "linkpreviewfixture".clone_into(&mut profile.username);
    profile.email = Some(email.to_owned());
    profile.email_verified = true;
    iam_domain::port::browser_session::ProviderAuthentication {
        tokens: resources::success_tokens(),
        profile,
    }
}

async fn bind_and_prepare(witness: &Witness, session: &Session) -> anyhow::Result<[u8; 32]> {
    let (consumed, browser_hash) = bind_callback(witness, session).await?;
    witness
        .store
        .prepare_link(
            &session.reference,
            &consumed,
            browser_hash,
            link_authentication(SUBJECT, SECONDARY),
            Some(witness.policy),
        )
        .await?;
    Ok(browser_hash)
}

async fn assert_committed_link(witness: &Witness, session: &Session) -> anyhow::Result<()> {
    let reference_hash = format!("{:x}", Sha256::digest(session.reference.as_bytes()));
    let row = witness.writer.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT
         (SELECT COUNT(*) FROM provider_tokens WHERE user_id=$1) AS links,
         (SELECT COUNT(*) FROM provider_tokens
          WHERE user_id=$1 AND provider='github' AND provider_user_id=$2) AS matching_links,
         (SELECT COUNT(*) FROM user_emails WHERE user_id=$1) AS emails,
         (SELECT COUNT(*) FROM user_emails
          WHERE user_id=$1 AND email=$3 AND NOT is_primary AND is_verified) AS secondary,
         (SELECT COUNT(*) FROM refresh_tokens WHERE user_id=$1) AS refreshes,
         (SELECT COUNT(*) FROM iam_browser_states WHERE user_id=$1 AND kind='session') AS sessions,
         (SELECT COUNT(*) FROM iam_browser_link_attempts WHERE session_reference_hash=$4
          AND status='consumed' AND preparation_digest IS NULL AND preparation_payload IS NULL) AS consumed",
        [session.owner.into(), SUBJECT.into(), SECONDARY.into(), reference_hash.into()],
    )).await?.context("missing committed Link counts")?;
    for field in [
        "links",
        "matching_links",
        "secondary",
        "sessions",
        "consumed",
    ] {
        ensure!(
            row.try_get::<i64>("", field)? == 1,
            "confirmation must persist exactly one {field}"
        );
    }
    ensure!(
        row.try_get::<i64>("", "emails")? == 2,
        "one primary plus one secondary address"
    );
    ensure!(
        row.try_get::<i64>("", "refreshes")? == 0,
        "Link must not issue platform refresh credentials"
    );
    let digest = Sha256::digest(session.reference.as_bytes()).to_vec();
    let replay = witness
        .ledger
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM iam_browser_replay.consumed WHERE session_digest=$1",
            [digest.into()],
        ))
        .await?
        .context("missing replay ledger witness")?;
    ensure!(
        replay.try_get::<i64>("", "count")? == 4,
        "START, two COMPLETE calls and CONFIRM must consume four fresh proofs in the real ledger"
    );
    Ok(())
}

async fn happy_path(witness: &Witness) -> anyhow::Result<()> {
    let session = seed_session(witness, false).await?;
    let before = snapshot(&witness.writer, session.owner).await?;
    let browser_hash = bind_and_prepare(witness, &session).await?;
    ensure!(
        snapshot(&witness.writer, session.owner).await? == before,
        "START and callback preparation must not change account, email, provider or session rows"
    );
    for _ in 0..2 {
        let complete = witness.signer.proof(
            &witness.key,
            &session.reference,
            0,
            BrowserOperation::GithubLinkComplete,
        );
        let preview = witness
            .store
            .preview_link(
                &session.reference,
                &complete,
                browser_hash,
                Some(witness.policy),
            )
            .await?;
        ensure!(
            preview.provider_login.as_deref() == Some("linkpreviewfixture")
                && preview.email.as_deref() == Some(SECONDARY),
            "each COMPLETE must return the same prepared provider display values"
        );
        ensure!(
            snapshot(&witness.writer, session.owner).await? == before,
            "COMPLETE must preserve all business rows until explicit confirmation"
        );
    }
    let confirm = witness.signer.proof(
        &witness.key,
        &session.reference,
        0,
        BrowserOperation::GithubLinkConfirm,
    );
    witness
        .store
        .confirm_link(
            &session.reference,
            &confirm,
            browser_hash,
            Some(witness.policy),
        )
        .await?;
    ensure!(
        snapshot(&witness.writer, session.owner).await?.0 == before.0,
        "confirmation must preserve the original primary address, profile, methods and session"
    );
    assert_committed_link(witness, &session).await
}

async fn stale_authentication(witness: &Witness) -> anyhow::Result<()> {
    let session = seed_session(witness, true).await?;
    let before = snapshot(&witness.writer, session.owner).await?;
    let proof = witness.signer.proof(
        &witness.key,
        &session.reference,
        0,
        BrowserOperation::GithubLinkStart,
    );
    let outcome = witness
        .store
        .start_link(&session.reference, &proof, Some(witness.policy))
        .await;
    ensure!(
        matches!(outcome, Err(BrowserLinkError::ReauthenticationRequired)),
        "a live session with a fresh proof but stale authentication must require sign-in again"
    );
    ensure!(
        snapshot(&witness.writer, session.owner).await? == before,
        "stale-auth refusal must leave the account, primary, methods and live session unchanged"
    );
    Ok(())
}

async fn mark_guided(witness: &Witness, session: &Session) -> anyhow::Result<()> {
    let changed = witness.writer.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE iam_browser_states SET guided_existing=true WHERE user_id=$1 AND kind='session'",
        [session.owner.into()],
    )).await?;
    ensure!(
        changed.rows_affected() == 1,
        "fixture must mark exactly the guided session"
    );
    Ok(())
}

async fn remove_existing_verification(witness: &Witness, session: &Session) -> anyhow::Result<()> {
    let changed = witness
        .writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE user_emails SET is_verified=false WHERE user_id=$1",
            [session.owner.into()],
        ))
        .await?;
    ensure!(
        changed.rows_affected() == 1,
        "fixture must leave the single existing address unverified"
    );
    Ok(())
}

async fn guided_requires_preexisting_verified_address(witness: &Witness) -> anyhow::Result<()> {
    // T-2: a guided START cannot bootstrap its verified-address prerequisite.
    let missing = seed_session_named(witness, false, "guidedmissing").await?;
    mark_guided(witness, &missing).await?;
    remove_existing_verification(witness, &missing).await?;
    let before = snapshot(&witness.writer, missing.owner).await?;
    let proof = witness.signer.proof(
        &witness.key,
        &missing.reference,
        0,
        BrowserOperation::GithubLinkStart,
    );
    let outcome = witness
        .store
        .start_link(&missing.reference, &proof, Some(witness.policy))
        .await;
    ensure!(
        matches!(outcome, Err(BrowserLinkError::VerifiedAddressRequired)),
        "T-2: guided START without any verified existing address must be refused"
    );
    ensure!(
        snapshot(&witness.writer, missing.owner).await? == before,
        "T-2: the guided prerequisite refusal must preserve all business rows"
    );

    // Also cover the callback-time gate, with a nonconflicting incoming verified
    // address: a provider's new address cannot satisfy the existing-address gate.
    let changed = seed_session_named(witness, false, "guidedchanged").await?;
    mark_guided(witness, &changed).await?;
    let (consumed, browser_hash) = bind_callback(witness, &changed).await?;
    remove_existing_verification(witness, &changed).await?;
    let before_callback = snapshot(&witness.writer, changed.owner).await?;
    let preparation = witness
        .store
        .prepare_link(
            &changed.reference,
            &consumed,
            browser_hash,
            link_authentication("876543211", "guided-incoming@example.invalid"),
            Some(witness.policy),
        )
        .await;
    ensure!(
        matches!(preparation, Err(BrowserLinkError::VerifiedAddressRequired)),
        "T-2: an incoming verified provider address cannot replace a pre-existing verified address"
    );
    ensure!(
        snapshot(&witness.writer, changed.owner).await? == before_callback,
        "T-2: refused callback preparation must not import an address or provider method"
    );
    Ok(())
}

async fn exercise(pg: &mut LogicalPostgres) -> anyhow::Result<()> {
    pg.initialize().await?;
    let ledger = pg.subscriber.as_ref().context("missing replay owner")?;
    let (password, _) = provision_roles(ledger).await;
    install_if_present(ledger).await;
    let witness = witness(pg, &password).await?;
    happy_path(&witness).await?;
    stale_authentication(&witness).await?;
    guided_requires_preexisting_verified_address(&witness).await
}

#[tokio::test]
#[serial_test::serial]
async fn s005_link_writer_stages_then_confirms_and_refuses_stale_authentication(
) -> anyhow::Result<()> {
    let mut pg = LogicalPostgres::start_with_tls().await?;
    let outcome = AssertUnwindSafe(tokio::time::timeout(
        std::time::Duration::from_secs(180),
        exercise(&mut pg),
    ))
    .catch_unwind()
    .await;
    // Same owned-fixture cleanup as the existing replay witness, including failure.
    let cleanup = pg.cleanup().await;
    if cleanup.is_err() {
        eprintln!("owned Link PostgreSQL cleanup failed; parent must reconcile tracked IDs");
    }
    match outcome {
        Err(panic) => std::panic::resume_unwind(panic),
        Ok(result) => result.context("Link writer witness exceeded its deadline")??,
    }
    cleanup
}
