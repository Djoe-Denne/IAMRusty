//! Writer-owned, browser-bound Signup preparation and atomic confirmation.

use aws_lc_rs::{
    aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM},
    rand::fill,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use iam_domain::{
    entity::{
        oauth_transaction::{hash_oauth_bytes, ConsumedOAuthTransaction, OAuthOperation},
        token::RefreshToken,
        user::User,
    },
    port::repository::oauth_transaction_repository::ProviderSignupError as Error,
};
use idp_connect_contract::{dto::ProviderTokens, ProviderAuthentication};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, RuntimeErr,
    Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

// Only serialized into an AEAD buffer. The preparation handle is the per-attempt
// key and only its digest is persisted; database access alone cannot open it.
#[derive(Serialize, Deserialize)]
struct PendingSignup {
    subject: String,
    email: String,
    verified: bool,
    avatar: Option<String>,
    tokens: ProviderTokens,
}

fn statement(sql: &str, values: impl IntoIterator<Item = sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

fn storage(_: DbErr) -> Error {
    Error::Storage
}

fn write_error(error: DbErr) -> Error {
    let (DbErr::Exec(RuntimeErr::SqlxError(error)) | DbErr::Query(RuntimeErr::SqlxError(error))) =
        error
    else {
        return Error::Storage;
    };
    if error.as_database_error().is_some_and(|error| {
        error.code().as_deref() == Some("23505")
            && matches!(
                error.constraint(),
                Some(
                    "users_username_unique"
                        | "idx_user_emails_email_unique"
                        | "idx_provider_tokens_provider_user_unique"
                )
            )
    }) {
        Error::Conflict
    } else {
        Error::Storage
    }
}

pub(super) async fn prepare(
    db: &DatabaseConnection,
    consumed: &ConsumedOAuthTransaction,
    authentication: ProviderAuthentication,
) -> Result<String, Error> {
    if consumed.operation() != &OAuthOperation::Signup {
        return Err(Error::InvalidPreparation);
    }
    let ProviderAuthentication { profile, tokens } = authentication;
    let provider = consumed.provider().as_str();
    let row = db.query_one_raw(statement(
        "SELECT EXISTS (SELECT 1 FROM provider_tokens WHERE provider=$1 AND provider_user_id=$2) AS linked,
                EXISTS (SELECT 1 FROM user_emails WHERE email=$3) AS occupied",
        [provider.into(), profile.id.as_str().into(), profile.email.clone().into()],
    )).await.map_err(storage)?.ok_or(Error::Storage)?;
    if row.try_get::<bool>("", "linked").map_err(storage)? {
        return Err(Error::Linked);
    }
    let email = profile
        .email
        .filter(|email| !email.trim().is_empty())
        .ok_or(Error::MissingEmail)?;
    if row.try_get::<bool>("", "occupied").map_err(storage)? {
        return Err(Error::Occupied);
    }
    let pending = PendingSignup {
        subject: profile.id,
        email,
        verified: profile.email_verified,
        avatar: profile.avatar_url,
        tokens,
    };
    let mut key = Zeroizing::new([0_u8; 32]);
    fill(key.as_mut()).map_err(|_| Error::Storage)?;
    let mut payload = Zeroizing::new(serde_json::to_vec(&pending).map_err(|_| Error::Storage)?);
    let cipher = RandomizedNonceKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| Error::Storage)?;
    let id = consumed.id();
    let nonce = cipher
        .seal_in_place_append_tag(Aad::from(id.as_bytes()), &mut *payload)
        .map_err(|_| Error::Storage)?;
    let mut sealed = nonce.as_ref().to_vec();
    sealed.extend_from_slice(&payload);
    let digest = hash_oauth_bytes(key.as_ref()).to_vec();
    let updated = db
        .execute_raw(statement(
            "UPDATE oauth_transactions SET preparation_digest=$2,preparation_payload=$3
         WHERE id=$1 AND operation='signup' AND consumed_at IS NOT NULL
           AND preparation_digest IS NULL AND expires_at>clock_timestamp()",
            [id.into(), digest.into(), sealed.into()],
        ))
        .await
        .map_err(storage)?;
    if updated.rows_affected() != 1 {
        return Err(Error::InvalidPreparation);
    }
    Ok(URL_SAFE_NO_PAD.encode(key.as_ref()))
}

fn preparation_key(handle: &str) -> Result<Zeroizing<Vec<u8>>, Error> {
    if handle.len() != 43 {
        return Err(Error::InvalidPreparation);
    }
    let key = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(handle)
            .map_err(|_| Error::InvalidPreparation)?,
    );
    if key.len() != 32 || URL_SAFE_NO_PAD.encode(&*key) != handle {
        return Err(Error::InvalidPreparation);
    }
    Ok(key)
}

pub(super) async fn check(
    db: &DatabaseConnection,
    handle: &str,
    browser_hash: [u8; 32],
) -> Result<(), Error> {
    let key = preparation_key(handle)?;
    db.query_one_raw(statement(
        "SELECT 1 FROM oauth_transactions WHERE preparation_digest=$1 AND browser_nonce_hash=$2
         AND operation='signup' AND consumed_at IS NOT NULL AND expires_at>clock_timestamp()",
        [
            hash_oauth_bytes(&key).to_vec().into(),
            browser_hash.to_vec().into(),
        ],
    ))
    .await
    .map_err(storage)?
    .map(|_| ())
    .ok_or(Error::InvalidPreparation)
}

pub(super) async fn confirm(
    db: &DatabaseConnection,
    handle: &str,
    browser_hash: [u8; 32],
    username: String,
    refresh: &RefreshToken,
    issuer: &str,
) -> Result<(User, String), Error> {
    let key = preparation_key(handle)?;
    let tx = db.begin().await.map_err(storage)?;
    let row = tx
        .query_one_raw(statement(
            "SELECT id,provider,preparation_payload FROM oauth_transactions
         WHERE preparation_digest=$1 AND browser_nonce_hash=$2 AND operation='signup'
           AND consumed_at IS NOT NULL AND expires_at>clock_timestamp() FOR UPDATE",
            [
                hash_oauth_bytes(&key).to_vec().into(),
                browser_hash.to_vec().into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::InvalidPreparation)?;
    let id: Uuid = row.try_get("", "id").map_err(storage)?;
    let provider: String = row.try_get("", "provider").map_err(storage)?;
    let sealed: Vec<u8> = row.try_get("", "preparation_payload").map_err(storage)?;
    let (nonce, ciphertext) = sealed.split_at_checked(12).ok_or(Error::Storage)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| Error::Storage)?;
    let cipher = RandomizedNonceKey::new(&AES_256_GCM, &key).map_err(|_| Error::Storage)?;
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    let pending: PendingSignup = serde_json::from_slice(
        cipher
            .open_in_place(nonce, Aad::from(id.as_bytes()), &mut plaintext)
            .map_err(|_| Error::Storage)?,
    )
    .map_err(|_| Error::Storage)?;
    let user_id = refresh.user_id;
    let now = chrono::Utc::now();
    if refresh.auth_epoch != 0 || !refresh.is_valid || refresh.expires_at <= now {
        return Err(Error::Storage);
    }
    let updated = tx
        .execute_raw(statement(
            "UPDATE oauth_transactions SET preparation_digest=NULL,preparation_payload=NULL
         WHERE id=$1 AND expires_at>clock_timestamp()",
            [id.into()],
        ))
        .await
        .map_err(storage)?;
    if updated.rows_affected() != 1 {
        return Err(Error::InvalidPreparation);
    }

    let timestamp = now.naive_utc();
    insert_signup_account(&tx, user_id, &username, issuer, &pending, timestamp).await?;
    tx.execute_raw(statement(
        "INSERT INTO provider_tokens (user_id,provider,provider_user_id,access_token,refresh_token,expires_in,created_at,updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$7)",
        [user_id.into(), provider.into(), pending.subject.into(), pending.tokens.access_token.into(),
         pending.tokens.refresh_token.into(),
         pending.tokens.expires_in.map(|seconds| i32::try_from(seconds).unwrap_or(i32::MAX)).into(),
         timestamp.into()],
    )).await.map_err(write_error)?;
    tx.execute_raw(statement(
        "INSERT INTO refresh_tokens (id,user_id,token,is_valid,created_at,expires_at,auth_epoch)
         VALUES ($1,$2,$3,true,$4,$5,'0')",
        [
            refresh.id.into(),
            user_id.into(),
            RefreshToken::hash_token(&refresh.token).into(),
            refresh.created_at.fixed_offset().into(),
            refresh.expires_at.fixed_offset().into(),
        ],
    ))
    .await
    .map_err(storage)?;
    tx.commit().await.map_err(storage)?;
    Ok((
        User {
            id: user_id,
            username: Some(username),
            password_hash: None,
            avatar_url: pending.avatar,
            auth_epoch: 0,
            created_at: now,
            updated_at: now,
        },
        pending.email,
    ))
}

async fn insert_signup_account(
    tx: &DatabaseTransaction,
    user_id: Uuid,
    username: &str,
    issuer: &str,
    pending: &PendingSignup,
    timestamp: chrono::NaiveDateTime,
) -> Result<(), Error> {
    tx.execute_raw(statement(
        "INSERT INTO users (id,username,avatar_url,created_at,updated_at) VALUES ($1,$2,$3,$4,$4)",
        [
            user_id.into(),
            username.into(),
            pending.avatar.clone().into(),
            timestamp.into(),
        ],
    ))
    .await
    .map_err(write_error)?;
    tx.execute_raw(statement(
        "INSERT INTO identities (id,user_id,issuer,subject,kind,created_at,updated_at)
         VALUES ($1,$2,$3,$4,'platform',$5,$5)",
        [
            Uuid::new_v4().into(),
            user_id.into(),
            issuer.into(),
            user_id.to_string().into(),
            timestamp.into(),
        ],
    ))
    .await
    .map_err(write_error)?;
    tx.execute_raw(statement(
        "INSERT INTO user_emails (id,user_id,email,is_primary,is_verified,created_at,updated_at)
         VALUES ($1,$2,$3,true,$4,$5,$5)",
        [
            Uuid::new_v4().into(),
            user_id.into(),
            pending.email.as_str().into(),
            pending.verified.into(),
            timestamp.into(),
        ],
    ))
    .await
    .map_err(write_error)?;
    Ok(())
}
