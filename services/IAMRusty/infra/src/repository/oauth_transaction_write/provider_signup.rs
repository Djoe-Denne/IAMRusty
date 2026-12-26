//! Writer-owned, browser-bound Signup preparation and atomic confirmation.

use crate::repository::browser_session::preparation;
use iam_domain::{
    entity::oauth_transaction::hash_oauth_bytes,
    port::repository::oauth_transaction_repository::ProviderSignupError as Error,
};
use idp_connect_contract::dto::ProviderTokens;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod browser;
pub mod enterprise;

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

struct SignupAccount<'a> {
    email: &'a str,
    verified: bool,
    avatar: Option<&'a str>,
}

async fn insert_signup_account(
    tx: &DatabaseTransaction,
    user_id: Uuid,
    username: &str,
    issuer: &str,
    pending: SignupAccount<'_>,
    timestamp: chrono::NaiveDateTime,
    on_error: fn(DbErr) -> Error,
) -> Result<(), Error> {
    tx.execute_raw(statement(
        "INSERT INTO users (id,username,avatar_url,created_at,updated_at) VALUES ($1,$2,$3,$4,$4)",
        [
            user_id.into(),
            username.into(),
            pending.avatar.map(str::to_owned).into(),
            timestamp.into(),
        ],
    ))
    .await
    .map_err(on_error)?;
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
    .map_err(on_error)?;
    tx.execute_raw(statement(
        "INSERT INTO user_emails (id,user_id,email,is_primary,is_verified,created_at,updated_at)
         VALUES ($1,$2,$3,true,$4,$5,$5)",
        [
            Uuid::new_v4().into(),
            user_id.into(),
            pending.email.into(),
            pending.verified.into(),
            timestamp.into(),
        ],
    ))
    .await
    .map_err(on_error)?;
    Ok(())
}

fn seal<T: Serialize>(key: &[u8], id: Uuid, value: &T) -> Result<Vec<u8>, Error> {
    preparation::seal(key, id, value).map_err(|_| Error::Storage)
}

fn open<T: serde::de::DeserializeOwned>(key: &[u8], id: Uuid, sealed: &[u8]) -> Result<T, Error> {
    preparation::open(key, id, sealed).map_err(|_| Error::Storage)
}

async fn insert_signup_link(
    tx: &DatabaseTransaction,
    user_id: Uuid,
    provider: &str,
    pending: &PendingSignup,
    timestamp: chrono::NaiveDateTime,
    on_error: fn(DbErr) -> Error,
) -> Result<(), Error> {
    let (sealed_access, sealed_refresh) = crate::repository::token_cipher::seal_token_pair(
        user_id,
        provider,
        &pending.tokens.access_token,
        pending.tokens.refresh_token.as_deref(),
    )
    .map_err(on_error)?;
    tx.execute_raw(statement(
        "INSERT INTO provider_tokens (user_id,provider,provider_user_id,access_token,refresh_token,expires_in,created_at,updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$7)",
        [user_id.into(), provider.into(), pending.subject.as_str().into(),
         sealed_access.into(), sealed_refresh.into(),
         pending.tokens.expires_in.map(|seconds| i32::try_from(seconds).unwrap_or(i32::MAX)).into(),
         timestamp.into()],
    )).await.map_err(on_error)?;
    Ok(())
}
