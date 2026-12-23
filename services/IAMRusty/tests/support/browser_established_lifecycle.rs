//! Real writer + shared TLS replay ledger lifecycle witness, not HTTP/logout-barrier proof.
//! Register beside `replay_ledger` in `password_recovery_replica`, then call exercise
//! after replay SQL/roles are installed on `LogicalPostgres::start_with_tls()`.
use super::logical_postgres::LogicalPostgres;
use crate::fixtures::DbFixtures;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use browser_session_proof::{
    challenge::{ChallengeKey, SessionBinding},
    reference::session_digest,
    BrowserPublicKey,
};
use chrono::{DateTime, Utc};
use iam_domain::port::browser_session::{
    BrowserOperation, BrowserSessionError, BrowserSessionStore,
};
use iam_infra::repository::{browser_session::PostgresBrowserSessionStore, totp::SeaOrmTotpStore};
use iammigration::{Migrator, MigratorTrait};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::sync::Arc;
use uuid::Uuid;

pub(super) const ORIGIN: &str = "https://lifecycle.example.invalid";
const SECRET: [u8; 32] = [0x71; 32];

pub(super) struct Signer {
    pub(super) public_jwk: String,
    header: Header,
    key: EncodingKey,
    thumbprint: [u8; 32],
}

impl Signer {
    pub(super) fn new() -> Self {
        // Same native ES256 recipe as support/browser_session_client.rs.
        let pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .unwrap_or_else(|_| panic!("lifecycle fixture key generation failed"));
        let point = pair.public_key_raw();
        assert!(
            point.len() == 65 && point[0] == 4,
            "fixture requires an uncompressed P-256 point"
        );
        let jwk = json!({
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        });
        let public_jwk = jwk.to_string();
        let thumbprint = BrowserPublicKey::parse(&public_jwk)
            .and_then(|key| key.thumbprint_digest())
            .unwrap_or_else(|_| panic!("lifecycle fixture public key parsing failed"));
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("dpop+jwt".into());
        header.jwk = Some(
            serde_json::from_value(jwk)
                .unwrap_or_else(|_| panic!("lifecycle fixture JOSE key parsing failed")),
        );
        let key = EncodingKey::from_ec_pem(pair.serialize_pem().as_bytes())
            .unwrap_or_else(|_| panic!("lifecycle fixture signer setup failed"));
        Self {
            public_jwk,
            header,
            key,
            thumbprint,
        }
    }

    pub(super) fn signup_proof(&self, nonce: &str, route: &str) -> anyhow::Result<String> {
        self.signup_proof_with_body(nonce, route, b"{}")
    }

    pub(super) fn signup_proof_with_body(
        &self,
        nonce: &str,
        route: &str,
        body: &[u8],
    ) -> anyhow::Result<String> {
        Ok(jsonwebtoken::encode(
            &self.header,
            &json!({
                "htm": "POST", "htu": format!("{ORIGIN}/iam/api/browser/{route}"),
                "iat": Utc::now().timestamp(), "jti": Uuid::new_v4().simple().to_string(),
                "nonce": nonce,
                "payload_hash": browser_session_proof::sha256_body_claim(body),
            }),
            &self.key,
        )?)
    }

    pub(super) fn proof(
        &self,
        challenge_key: &ChallengeKey,
        reference: &str,
        session_epoch: u64,
        operation: BrowserOperation,
    ) -> String {
        self.proof_with_body(challenge_key, reference, session_epoch, operation, b"{}")
    }

    pub(super) fn proof_with_body(
        &self,
        challenge_key: &ChallengeKey,
        reference: &str,
        session_epoch: u64,
        operation: BrowserOperation,
        body: &[u8],
    ) -> String {
        // Challenge epoch is the actual session row's epoch, even after reset.
        let digest = session_digest(reference)
            .unwrap_or_else(|_| panic!("lifecycle fixture reference digest failed"));
        let (operation_name, route) = match operation {
            BrowserOperation::Renew => ("renew", "renew"),
            BrowserOperation::Logout => ("logout", "logout"),
            BrowserOperation::GithubLinkStart => ("github_link_start", "github/link/start"),
            BrowserOperation::GithubLinkComplete => {
                ("github_link_complete", "github/link/complete")
            }
            BrowserOperation::GithubLinkConfirm => ("github_link_confirm", "github/link/confirm"),
            BrowserOperation::EnterpriseTestStart => {
                ("enterprise_test_start", "enterprise/test/start")
            }
            BrowserOperation::EnterpriseLinkStart => {
                ("enterprise_link_start", "enterprise/link/start")
            }
            BrowserOperation::EnterpriseLinkComplete => {
                ("enterprise_link_complete", "enterprise/link/complete")
            }
            BrowserOperation::EnterpriseLinkConfirm => {
                ("enterprise_link_confirm", "enterprise/link/confirm")
            }
            BrowserOperation::EnterpriseLinkCancel => {
                ("enterprise_link_cancel", "enterprise/link/cancel")
            }
            _ => panic!("established writer witness received an unsupported operation"),
        };
        let uri = format!("{ORIGIN}/iam/api/browser/{route}");
        let binding = SessionBinding {
            session_digest: &digest,
            auth_epoch: session_epoch,
            key_thumbprint: &self.thumbprint,
            operation: operation_name,
            method: "POST",
            uri: &uri,
        };
        let now = Utc::now() - chrono::TimeDelta::seconds(1);
        let nonce = challenge_key
            .issue(&binding, now)
            .unwrap_or_else(|_| panic!("lifecycle fixture challenge issuance failed"));
        jsonwebtoken::encode(
            &self.header,
            &json!({
                "htm": "POST", "htu": uri, "iat": now.timestamp(),
                "jti": Uuid::new_v4().simple().to_string(), "nonce": nonce,
                "payload_hash": browser_session_proof::sha256_body_claim(body),
            }),
            &self.key,
        )
        .unwrap_or_else(|_| panic!("lifecycle fixture ES256 signing failed"))
    }
}

struct State {
    session_epoch: u64,
    user_epoch: u64,
    idle: DateTime<Utc>,
    absolute: DateTime<Utc>,
    terminated: bool,
}

async fn state(writer: &DatabaseConnection, reference_hash: &str) -> State {
    let row = writer
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT s.auth_epoch AS session_epoch, u.auth_epoch AS user_epoch, \
         s.idle_expires_at, s.expires_at, s.terminated \
         FROM public.iam_browser_states s JOIN public.users u ON u.id=s.user_id \
         WHERE s.reference_hash=$1",
            [reference_hash.into()],
        ))
        .await
        .unwrap_or_else(|_| panic!("lifecycle committed state read failed"))
        .unwrap_or_else(|| panic!("lifecycle synthetic session row is missing"));
    let epoch = |column| -> u64 {
        let text: String = row
            .try_get("", column)
            .unwrap_or_else(|_| panic!("lifecycle epoch decoding failed"));
        text.parse()
            .unwrap_or_else(|_| panic!("lifecycle epoch is not an unsigned integer"))
    };
    State {
        session_epoch: epoch("session_epoch"),
        user_epoch: epoch("user_epoch"),
        idle: row
            .try_get("", "idle_expires_at")
            .unwrap_or_else(|_| panic!("lifecycle idle deadline decoding failed")),
        absolute: row
            .try_get("", "expires_at")
            .unwrap_or_else(|_| panic!("lifecycle absolute deadline decoding failed")),
        terminated: row
            .try_get("", "terminated")
            .unwrap_or_else(|_| panic!("lifecycle termination decoding failed")),
    }
}

async fn seed(writer: &Arc<DatabaseConnection>, signer: &Signer, reference_hash: &str) -> Uuid {
    Migrator::up(writer.as_ref(), None)
        .await
        .unwrap_or_else(|_| panic!("fresh lifecycle writer migration failed"));
    let user = DbFixtures::create_user_with_email_password(
        writer,
        "established-lifecycle@example.invalid",
        "LifecycleFixture1a!",
        Some("lifecyclewriter"),
    )
    .await
    .unwrap_or_else(|_| panic!("lifecycle synthetic account setup failed"));
    let inserted = writer.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO public.iam_browser_states \
         (reference_hash,issuer,kind,public_jwk,user_id,auth_epoch,created_at,expires_at,idle_expires_at) \
         VALUES ($1,$2,'session',$3,$4,'0',clock_timestamp(), \
         clock_timestamp()+INTERVAL '12 hours',clock_timestamp()+INTERVAL '1 minute')",
        [reference_hash.into(), ORIGIN.into(), signer.public_jwk.clone().into(), user.id().into()],
    )).await.unwrap_or_else(|_| panic!("lifecycle synthetic session setup failed"));
    assert!(
        inserted.rows_affected() == 1,
        "lifecycle setup must insert one session"
    );
    user.id()
}

fn assert_refused(result: &Result<(), BrowserSessionError>) {
    assert!(
        matches!(result, Err(BrowserSessionError::SessionUnavailable)),
        "lifecycle must definitively refuse, not report a storage/transport setup failure"
    );
}

async fn replay_entries(owner: &DatabaseConnection, reference: &str) -> i64 {
    let digest = Sha256::digest(reference.as_bytes()).to_vec();
    let row = owner
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM iam_browser_replay.consumed WHERE session_digest=$1",
            [digest.into()],
        ))
        .await
        .unwrap_or_else(|_| panic!("lifecycle shared replay observation failed"))
        .unwrap_or_else(|| panic!("lifecycle replay count row is missing"));
    row.try_get("", "count")
        .unwrap_or_else(|_| panic!("lifecycle replay count decoding failed"))
}

async fn renew_then_reset(
    writer: &DatabaseConnection,
    ledger: &DatabaseConnection,
    store: &PostgresBrowserSessionStore,
    signer: &Signer,
    key: &ChallengeKey,
    reference: &str,
    user: Uuid,
) {
    let hash = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let before = state(writer, &hash).await;
    let spent_before = replay_entries(ledger, reference).await;
    assert!(
        before.session_epoch == before.user_epoch && !before.terminated,
        "positive renewal requires a live session at the current writer epoch"
    );
    let proof = signer.proof(
        key,
        reference,
        before.session_epoch,
        BrowserOperation::Renew,
    );
    assert!(
        store
            .established_lifecycle(BrowserOperation::Renew, reference, &proof)
            .await
            .is_ok(),
        "real ES256 renewal with TLS replay consumption must succeed"
    );
    let renewed = state(writer, &hash).await;
    assert!(
        replay_entries(ledger, reference).await == spent_before + 1,
        "successful renewal must commit one entry in the real shared replay ledger"
    );
    assert!(
        renewed.idle > before.idle
            && renewed.idle <= renewed.absolute
            && renewed.absolute == before.absolute
            && !renewed.terminated,
        "renewal must commit an extended idle deadline without extending absolute lifetime"
    );
    assert_refused(
        &store
            .established_lifecycle(BrowserOperation::Renew, reference, &proof)
            .await,
    );
    assert!(
        replay_entries(ledger, reference).await == spent_before + 1,
        "duplicate renewal must not add another replay entry"
    );
    assert!(
        state(writer, &hash).await.idle == renewed.idle,
        "replaying a renewal must not touch the idle deadline"
    );

    let reset = writer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE public.users SET auth_epoch='1' WHERE id=$1 AND auth_epoch='0'",
            [user.into()],
        ))
        .await
        .unwrap_or_else(|_| panic!("lifecycle writer epoch reset failed"));
    assert!(
        reset.rows_affected() == 1,
        "writer reset must advance the synthetic account"
    );
    let reset_state = state(writer, &hash).await;
    assert!(
        reset_state.user_epoch == 1 && reset_state.session_epoch == 0,
        "reset must commit an epoch mismatch before the next renewal"
    );
    let proof = signer.proof(
        key,
        reference,
        reset_state.session_epoch,
        BrowserOperation::Renew,
    );
    assert_refused(
        &store
            .established_lifecycle(BrowserOperation::Renew, reference, &proof)
            .await,
    );
    let refused = state(writer, &hash).await;
    assert!(
        refused.idle == renewed.idle && !refused.terminated,
        "post-reset renewal refusal must not renew or terminate the session"
    );
}

async fn logout_and_confirm(
    writer: &DatabaseConnection,
    ledger: &DatabaseConnection,
    store: &PostgresBrowserSessionStore,
    signer: &Signer,
    key: &ChallengeKey,
    reference: &str,
) {
    let hash = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let before = state(writer, &hash).await;
    let spent_before = replay_entries(ledger, reference).await;
    assert!(
        before.user_epoch > before.session_epoch && !before.terminated,
        "logout control must begin after the committed reset"
    );
    let first = signer.proof(
        key,
        reference,
        before.session_epoch,
        BrowserOperation::Logout,
    );
    assert!(
        store
            .established_lifecycle(BrowserOperation::Logout, reference, &first)
            .await
            .is_ok(),
        "proof-bound logout must remain available after reset"
    );
    let terminated = state(writer, &hash).await;
    assert!(
        replay_entries(ledger, reference).await == spent_before + 1,
        "successful logout must commit one shared replay entry"
    );
    assert!(
        terminated.terminated
            && terminated.idle == before.idle
            && terminated.absolute == before.absolute,
        "logout must commit termination without renewing the session"
    );
    assert_refused(
        &store
            .established_lifecycle(BrowserOperation::Logout, reference, &first)
            .await,
    );
    let confirmed_state = state(writer, &hash).await;
    assert!(
        replay_entries(ledger, reference).await == spent_before + 1,
        "replaying logout must not add another replay entry"
    );
    assert!(
        confirmed_state.terminated,
        "replay refusal must preserve committed termination"
    );
    let fresh = signer.proof(
        key,
        reference,
        confirmed_state.session_epoch,
        BrowserOperation::Logout,
    );
    assert!(
        store
            .established_lifecycle(BrowserOperation::Logout, reference, &fresh)
            .await
            .is_ok(),
        "a fresh proof must confirm an already committed logout"
    );
    assert_refused(
        &store
            .established_lifecycle(BrowserOperation::Logout, reference, &fresh)
            .await,
    );
    let final_state = state(writer, &hash).await;
    assert!(
        replay_entries(ledger, reference).await == spent_before + 2,
        "fresh logout confirmation must commit exactly one additional replay entry"
    );
    assert!(
        final_state.terminated
            && final_state.idle == before.idle
            && final_state.absolute == before.absolute,
        "repeat confirmation and replay refusal must preserve the terminated session"
    );
}

pub(super) async fn exercise(pg: &LogicalPostgres, replay_password: &str) {
    let writer = pg
        .writer
        .as_ref()
        .unwrap_or_else(|| panic!("lifecycle witness requires a fresh initialized writer"));
    let dsn = pg
        .replay_dsn(replay_password)
        .unwrap_or_else(|_| panic!("lifecycle verify-full replay DSN setup failed"));
    let ledger = pg
        .subscriber
        .as_ref()
        .unwrap_or_else(|| panic!("lifecycle witness requires the initialized shared ledger"));
    let signer = Signer::new();
    let reference = URL_SAFE_NO_PAD.encode([0x39; 32]);
    let hash = format!("{:x}", Sha256::digest(reference.as_bytes()));
    let user = seed(writer, &signer, &hash).await;
    let generation = Uuid::new_v4();
    let totp = Arc::new(
        SeaOrmTotpStore::new(writer.clone(), None)
            .unwrap_or_else(|_| panic!("lifecycle store dependency setup failed")),
    );
    let store =
        PostgresBrowserSessionStore::new(writer.clone(), ORIGIN.into(), ORIGIN.into(), totp)
            .with_established_lifecycle(&URL_SAFE_NO_PAD.encode(SECRET), generation, &dsn)
            .unwrap_or_else(|_| panic!("lifecycle store TLS replay configuration failed"));
    let key = ChallengeKey::new(SECRET, *generation.as_bytes());
    renew_then_reset(writer, ledger, &store, &signer, &key, &reference, user).await;
    logout_and_confirm(writer, ledger, &store, &signer, &key, &reference).await;
}
