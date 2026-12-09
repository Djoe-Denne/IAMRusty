//! T-1: actual IAM TLS callback dispatch on seeded server-owned Link staging.
//! START/edge admission and HTTP COMPLETE/CONFIRM are not qualified here.
use crate::{
    browser_session_client::{
        check_status, error, no_authenticated_cookie, no_store, safe_json, BrowserSession,
    },
    browser_tls, common, fixture_cleanup,
    fixtures::{
        idp_connect::{resources, IdpConnectFixtures},
        DbFixtures,
    },
    PASSWORD,
};
use anyhow::{ensure, Context as _};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_domain::{
    entity::{
        oauth_transaction::{hash_oauth_bytes, BeginOAuthTransaction, OAuthTransaction},
        provider::Provider,
    },
    port::browser_link::{BrowserLinkRecency, BrowserLinkStart, BrowserLinkStore},
};
use iam_http_server::oauth_state::OAuthState;
use iam_infra::repository::{
    browser_session::PostgresBrowserSessionStore, totp::SeaOrmTotpStore,
    SeaOrmOAuthTransactionWriteRepository,
};
use reqwest::{header, Client, Method, StatusCode};
use sea_orm::{ConnectionTrait as _, DatabaseBackend, Statement};
use serde_json::json;
use std::{fmt::Write as _, num::NonZeroU32, sync::Arc};
use uuid::Uuid;

struct Callback {
    owner: Uuid,
    cookies: String,
    state: String,
}

fn fixture_age() -> anyhow::Result<NonZeroU32> {
    // Explicit test-only duration, not a production or product policy decision.
    NonZeroU32::new(600).context("fixture requires a positive Link duration")
}

async fn signed_in_session(
    fixture: &common::TestFixture,
    base: &str,
    client: &Client,
) -> anyhow::Result<(Uuid, String)> {
    let email = "link-callback-owner@example.invalid";
    let owner = DbFixtures::create_user_with_email_password(
        &fixture.db(),
        email,
        PASSWORD,
        Some("linkcallbackowner"),
    )
    .await?;
    let mut browser = BrowserSession::new(client.clone(), base)?;
    let login = browser
        .signed(Method::POST, "password")
        .await?
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await?;
    check_status(
        &login,
        StatusCode::OK,
        "T-1 legitimate session prerequisite",
    )?;
    no_store(&login)?;
    browser.remember_cookies(&login)?;
    ensure!(
        browser.has_session(),
        "callback fixture requires an authenticated session"
    );
    let body = safe_json(login).await?;
    ensure!(
        body["state"] == "authenticated" && body["user"]["id"] == owner.id().to_string(),
        "callback fixture must authenticate its own verified account"
    );
    let request = browser.request(Method::GET, "account").build()?;
    let cookie = request
        .headers()
        .get(header::COOKIE)
        .context("missing legitimate session cookie")?
        .to_str()?
        .split(';')
        .map(str::trim)
        .find(|pair| pair.starts_with("__Host-oodhive_session="))
        .context("missing host session cookie")?
        .to_owned();
    Ok((owner.id(), cookie))
}

async fn seed_attempt(
    fixture: &common::TestFixture,
    owner: Uuid,
    reference: &str,
    base: &str,
) -> anyhow::Result<(PostgresBrowserSessionStore, BrowserLinkStart)> {
    let writer = fixture.db();
    let hash = hash_oauth_bytes(reference.as_bytes());
    let mut reference_hash = String::with_capacity(hash.len() * 2);
    for byte in hash {
        write!(reference_hash, "{byte:02x}")?;
    }
    let attempt_id = Uuid::new_v4();
    // Seed only the protocol checkpoint produced by an already admitted START.
    // Identity/key/epoch come from the real password-authenticated session row.
    // Both timestamps share one instant to respect the ten-minute constraint.
    let inserted = writer.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO iam_browser_link_attempts \
         (id,issuer,user_id,session_reference_hash,auth_epoch,flow_hash,status,created_at,expires_at) \
         SELECT $1,s.issuer,s.user_id,s.reference_hash,s.auth_epoch,$2,'pending',statement_timestamp(), \
                LEAST(s.expires_at,s.idle_expires_at,statement_timestamp()+INTERVAL '10 minutes') \
         FROM iam_browser_states s WHERE s.reference_hash=$3 AND s.user_id=$4 AND s.kind='session'",
        [attempt_id.into(), hash_oauth_bytes(attempt_id.as_bytes()).to_vec().into(),
         reference_hash.clone().into(), owner.into()],
    )).await?;
    ensure!(
        inserted.rows_affected() == 1,
        "fixture must stage exactly the current session's Link attempt"
    );
    let row = writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT issuer FROM iam_browser_states WHERE reference_hash=$1",
            [reference_hash.into()],
        ))
        .await?
        .context("missing authenticated session issuer")?;
    let issuer: String = row.try_get("", "issuer")?;
    let origin = base
        .strip_suffix("/iam")
        .context("expected prefixed TLS IAM base")?;
    let totp = Arc::new(SeaOrmTotpStore::new(writer.clone(), None)?);
    let store = PostgresBrowserSessionStore::new(writer, issuer, origin.to_owned(), totp);
    Ok((
        store,
        BrowserLinkStart {
            attempt_id,
            user_id: owner,
        },
    ))
}

async fn stage_callback(
    fixture: &common::TestFixture,
    base: &str,
    client: &Client,
) -> anyhow::Result<Callback> {
    let (owner, session_cookie) = signed_in_session(fixture, base, client).await?;
    let reference = session_cookie
        .strip_prefix("__Host-oodhive_session=")
        .context("invalid fixture cookie name")?;
    let (store, start) = seed_attempt(fixture, owner, reference, base).await?;
    let state = OAuthState::new_link(owner, "github");
    let encoded = state.encode()?;
    let nonce_bytes = rand::random::<[u8; 32]>();
    let browser_nonce = URL_SAFE_NO_PAD.encode(nonce_bytes);
    let repository = SeaOrmOAuthTransactionWriteRepository::new(fixture.db());
    OAuthTransaction::begin(
        &repository,
        BeginOAuthTransaction {
            nonce_hash: hash_oauth_bytes(state.nonce.as_bytes()),
            state_hash: hash_oauth_bytes(encoded.as_bytes()),
            browser_nonce_hash: hash_oauth_bytes(&nonce_bytes),
            browser_flow_hash: None,
            provider: Provider::parse_slug("github")?,
            operation: state.operation,
            redirect_uri: format!("{base}/api/auth/github/callback"),
            expires_at: state.exp,
            pkce_required: true,
        },
    )
    .await?;
    store
        .bind_link(
            reference,
            &start,
            hash_oauth_bytes(encoded.as_bytes()),
            Some(BrowserLinkRecency::new(fixture_age()?)),
        )
        .await?;
    Ok(Callback {
        owner,
        cookies: format!("{session_cookie}; __Host-iam-oauth-browser={browser_nonce}"),
        state: encoded,
    })
}

async fn business_snapshot(fixture: &common::TestFixture, owner: Uuid) -> anyhow::Result<String> {
    // Never print this snapshot: it includes local fixture credential values.
    let row = fixture
        .db()
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT jsonb_build_object(
          'user',(SELECT to_jsonb(t) FROM users t WHERE id=$1),
          'emails',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                    FROM user_emails t WHERE user_id=$1),
          'providers',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                       FROM provider_tokens t WHERE user_id=$1),
          'refresh',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.id),'[]'::jsonb)
                     FROM refresh_tokens t WHERE user_id=$1),
          'sessions',(SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY t.reference_hash),'[]'::jsonb)
                      FROM iam_browser_states t WHERE user_id=$1 AND kind='session')
         )::text AS snapshot",
            [owner.into()],
        ))
        .await?
        .context("missing callback business snapshot")?;
    Ok(row.try_get("", "snapshot")?)
}

async fn exercise_callback(cancelled: bool) -> anyhow::Result<()> {
    let (fixture, base, client) = Box::pin(
        browser_tls::setup_test_server_browser_tls_with_link_policy(fixture_age()?),
    )
    .await?;
    fixture_cleanup::run(&fixture, Box::pin(async {
        let idp = IdpConnectFixtures::service().await;
        idp.reset().await;
        if !cancelled {
            let mut profile = resources::github_arthur();
            "876543212".clone_into(&mut profile.id);
            profile.email = Some("callback-secondary@example.invalid".to_owned());
            idp.mock_complete_success("github", resources::success_tokens(), profile).await;
        }
        let staged = stage_callback(&fixture, &base, &client).await?;
        let before = business_snapshot(&fixture, staged.owner).await?;
        let mut request = client.get(format!("{base}/api/auth/github/callback"))
            .header(header::COOKIE, &staged.cookies);
        request = if cancelled {
            request.query(&[("state", staged.state.as_str()), ("error", "access_denied")])
        } else {
            request.query(&[("state", staged.state.as_str()), ("code", "fixture-link-code")])
        };
        let response = request.send().await
            .map_err(|_| anyhow::anyhow!("T-1 TLS callback transport failed"))?;
        if cancelled {
            error(response, StatusCode::BAD_REQUEST, "provider_cancelled").await?;
        } else {
            check_status(&response, StatusCode::SEE_OTHER, "T-1 staged Link callback")?;
            no_store(&response)?;
            no_authenticated_cookie(&response)?;
            ensure!(
                response.headers().get(header::LOCATION)
                    .is_some_and(|location| location == "/account/settings"),
                "T-1: Link callback must select settings without credentials in the destination"
            );
        }
        ensure!(
            business_snapshot(&fixture, staged.owner).await? == before,
            "T-1: callback preparation/cancellation must not mutate account, methods, email or session"
        );
        let expected_exchanges = usize::from(!cancelled);
        ensure!(
            idp.endpoint_counts().await == [0, expected_exchanges, 0, 0, 0],
            "T-1: only a successful callback exchanges once; cancellation never exchanges"
        );
        Ok(())
    })).await
}

#[tokio::test]
#[serial_test::serial]
async fn t1_staged_link_http_callback_prepares_and_redirects_without_business_writes(
) -> anyhow::Result<()> {
    exercise_callback(false).await
}

#[tokio::test]
#[serial_test::serial]
async fn t1_staged_link_http_callback_cancellation_returns_safe_refusal_without_business_writes(
) -> anyhow::Result<()> {
    exercise_callback(true).await
}
