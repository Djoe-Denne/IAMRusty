//! S-2: defensive recovery-issuance eligibility, without validating or consuming a token.
use crate::{common, fixture_cleanup, fixtures::DbFixtures};
use anyhow::{ensure, Context as _};
use iam_domain::{
    entity::{events::PasswordResetRequestedEvent, password_reset_token::PasswordResetToken},
    service::{IamOutboxUnitOfWork as _, PasswordResetRequestOutcome},
};
use iam_infra::transaction::IamOutboxUnitOfWorkImpl;
use reqwest::{Client, StatusCode};
use rustycog::outbox::OutboxRecorder;
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

async fn issuance_counts(
    fixture: &common::TestFixture,
    owner: Uuid,
    primary: &str,
    secondary: &str,
) -> anyhow::Result<[i64; 5]> {
    let row = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT
         (SELECT COUNT(*) FROM password_reset_tokens WHERE user_id=$1) AS tokens,
         (SELECT COUNT(*) FROM rustycog_outbox_events
          WHERE aggregate_id=$1 AND event_type='password_reset_requested') AS intents,
         (SELECT COUNT(*) FROM password_reset_email_cooldowns
          WHERE normalized_email=$2) AS primary_cooldown,
         (SELECT COUNT(*) FROM password_reset_email_cooldowns
          WHERE normalized_email=$3) AS secondary_cooldown,
         (SELECT COUNT(*) FROM password_reset_delivery_events
          WHERE normalized_email=$3) AS secondary_delivery",
            [owner.into(), primary.into(), secondary.into()],
        ))
        .await?
        .context("missing recovery issuance policy witness")?;
    Ok([
        row.try_get("", "tokens")?,
        row.try_get("", "intents")?,
        row.try_get("", "primary_cooldown")?,
        row.try_get("", "secondary_cooldown")?,
        row.try_get("", "secondary_delivery")?,
    ])
}

async fn request_acknowledgement(
    client: &Client,
    base: &str,
    email: &str,
) -> anyhow::Result<Value> {
    let response = client
        .post(format!("{base}/api/auth/password/reset-request"))
        .json(&json!({"email": email}))
        .send()
        .await?;
    ensure!(
        response.status() == StatusCode::OK,
        "recipient policy must retain the generic HTTP acknowledgement"
    );
    let body: Value = response.json().await?;
    ensure!(
        body == json!({
            "message": "If an account with that email exists, a password reset link has been sent.",
        }),
        "eligible and ineligible recipient feedback must use the same fixed safe acknowledgement"
    );
    Ok(body)
}

async fn assert_authoritative_recipient_gate(
    fixture: &common::TestFixture,
    base: &str,
    client: &Client,
) -> anyhow::Result<()> {
    let primary = "verified-recovery-primary@example.invalid";
    let secondary = "unverified-recovery-secondary@example.invalid";
    let owner = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        primary,
        "RecoveryPolicyFixture1a!",
        Some("recoverypolicyowner"),
    )
    .await?;
    DbFixtures::user_email()
        .user_id(owner.id())
        .email(secondary)
        .with_primary(false)
        .with_verified(false)
        .commit(fixture.db())
        .await?;
    ensure!(
        issuance_counts(fixture, owner.id(), primary, secondary).await? == [0, 0, 0, 0, 0],
        "recipient fixture must begin without any recovery issuance state"
    );
    let pool = fixture
        .database
        .as_ref()
        .context("recipient policy requires the real writer")?
        .pool
        .clone();
    let authority = IamOutboxUnitOfWorkImpl::new(pool, OutboxRecorder::new());
    // Normal typed issuance inputs only. No token validation, password reset,
    // delivery-link traversal or credential-changing operation is exercised.
    let raw = PasswordResetToken::generate_raw_token();
    let token = PasswordResetToken::new(owner.id(), &raw, 24);
    let event = PasswordResetRequestedEvent::new(
        owner.id(),
        secondary.to_owned(),
        &raw,
        token.expires_at,
        &delivery_envelope::fixture_key().public_key(),
    )?;
    let outcome = authority
        .issue_password_reset_email(secondary, &token, event)
        .await?;
    ensure!(
        issuance_counts(fixture, owner.id(), primary, secondary).await? == [0, 0, 0, 0, 0],
        "S-2: the authoritative gate must deny an unverified secondary without token, outbox, cooldown or delivery state"
    );
    ensure!(
        outcome == PasswordResetRequestOutcome::Suppressed,
        "S-2: ineligible recipient issuance must be suppressed, not accepted or reported as infrastructure failure"
    );
    let denied = request_acknowledgement(client, base, secondary).await?;
    ensure!(
        issuance_counts(fixture, owner.id(), primary, secondary).await? == [0, 0, 0, 0, 0],
        "S-2: the public ineligible request must also leave recovery issuance state absent"
    );
    let eligible = request_acknowledgement(client, base, primary).await?;
    ensure!(
        eligible == denied,
        "recipient eligibility must not change the public feedback"
    );
    ensure!(
        issuance_counts(fixture, owner.id(), primary, secondary).await? == [1, 1, 1, 0, 0],
        "the verified primary must retain exactly one token/intent/cooldown while the secondary stays untouched"
    );
    Ok(())
}

#[tokio::test]
#[serial_test::serial]
async fn s2_authoritative_recovery_denies_unverified_secondary_and_preserves_verified_primary(
) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(common::setup_test_server())
        .await
        .map_err(|_| anyhow::anyhow!("recovery recipient fixture startup failed"))?;
    fixture_cleanup::run(
        &fixture,
        Box::pin(assert_authoritative_recipient_gate(
            &fixture, &base, &client,
        )),
    )
    .await
}
