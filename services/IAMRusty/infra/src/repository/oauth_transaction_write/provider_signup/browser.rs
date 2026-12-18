//! Browser-only preparation keys: derived in memory, never stored or delivered.
use super::{
    hash_oauth_bytes, insert_signup_account, insert_signup_link, open, seal, statement, storage,
    Error, PendingSignup,
};
use crate::repository::browser_session::preparation::{derive_key, PreparationError};
use iam_domain::port::browser_session::BrowserSignupMetadata;
use idp_connect_contract::ProviderAuthentication;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, RuntimeErr};
use uuid::Uuid;
use zeroize::Zeroizing;

const PURPOSE: &[u8] = b"oodhive/iam/browser-github-signup/aead/v1";

fn key(reference: &str, id: Uuid) -> Result<Zeroizing<[u8; 32]>, Error> {
    derive_key(reference, id, PURPOSE).map_err(|error| match error {
        PreparationError::InvalidBinding => Error::InvalidPreparation,
        PreparationError::Unavailable => Error::Storage,
    })
}

async fn eligible(
    tx: &DatabaseTransaction,
    subject: &str,
    email: Option<&str>,
) -> Result<(), Error> {
    let row = tx.query_one_raw(statement(
        "SELECT EXISTS (SELECT 1 FROM provider_tokens WHERE provider='github' AND provider_user_id=$1) AS linked,
         EXISTS (SELECT 1 FROM user_emails WHERE email=$2) AS occupied",
        [subject.into(), email.map(str::to_owned).into()],
    )).await.map_err(storage)?.ok_or(Error::Storage)?;
    if row.try_get::<bool>("", "linked").map_err(storage)? {
        return Err(Error::Linked);
    }
    if row.try_get::<bool>("", "occupied").map_err(storage)? {
        return Err(Error::Occupied);
    }
    Ok(())
}

pub async fn prepare(
    tx: &DatabaseTransaction,
    id: Uuid,
    reference: &str,
    browser_hash: [u8; 32],
    mut authentication: ProviderAuthentication,
) -> Result<(), Error> {
    authentication.profile.email = authentication
        .profile
        .email
        .filter(|email| !email.trim().is_empty());
    eligible(
        tx,
        &authentication.profile.id,
        authentication.profile.email.as_deref(),
    )
    .await?;
    let key = key(reference, id)?;
    let sealed = seal(key.as_ref(), id, &authentication)?;
    if sealed.len() > 65_536 {
        return Err(Error::Storage);
    }
    let changed = tx.execute_raw(statement(
        "UPDATE oauth_transactions SET preparation_digest=$2,preparation_payload=$3
         WHERE id=$1 AND operation='signup' AND provider='github' AND browser_nonce_hash=$4
         AND consumed_at IS NOT NULL AND preparation_digest IS NULL AND expires_at>clock_timestamp()",
        [id.into(), hash_oauth_bytes(key.as_ref()).to_vec().into(), sealed.into(), browser_hash.to_vec().into()],
    )).await.map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::InvalidPreparation);
    }
    Ok(())
}

async fn load(
    tx: &DatabaseTransaction,
    id: Uuid,
    reference: &str,
    browser_hash: [u8; 32],
) -> Result<ProviderAuthentication, Error> {
    let key = key(reference, id)?;
    let row = tx
        .query_one_raw(statement(
            "SELECT preparation_payload FROM oauth_transactions WHERE id=$1 AND provider='github'
         AND operation='signup' AND browser_nonce_hash=$2 AND preparation_digest=$3
         AND consumed_at IS NOT NULL AND expires_at>clock_timestamp() FOR UPDATE",
            [
                id.into(),
                browser_hash.to_vec().into(),
                hash_oauth_bytes(key.as_ref()).to_vec().into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::InvalidPreparation)?;
    let sealed: Vec<u8> = row.try_get("", "preparation_payload").map_err(storage)?;
    open(key.as_ref(), id, &sealed)
}

pub async fn metadata(
    tx: &DatabaseTransaction,
    id: Uuid,
    reference: &str,
    browser_hash: [u8; 32],
) -> Result<BrowserSignupMetadata, Error> {
    let authentication = load(tx, id, reference, browser_hash).await?;
    eligible(
        tx,
        &authentication.profile.id,
        authentication.profile.email.as_deref(),
    )
    .await?;
    Ok(BrowserSignupMetadata {
        username_suggestion: authentication.profile.username,
        email: authentication.profile.email,
    })
}

pub(super) fn browser_write_error(error: &DbErr) -> Error {
    if let DbErr::Exec(RuntimeErr::SqlxError(error)) | DbErr::Query(RuntimeErr::SqlxError(error)) =
        error
    {
        if let Some(error) = error.as_database_error() {
            if error.code().as_deref() == Some("23505") {
                return match error.constraint() {
                    Some("idx_user_emails_email_unique") => Error::Occupied,
                    Some("idx_provider_tokens_provider_user_unique") => Error::Linked,
                    Some("users_username_unique") => Error::InvalidUsername,
                    _ => Error::Storage,
                };
            }
        }
    }
    Error::Storage
}

pub struct Confirmation<'a> {
    pub id: Uuid,
    pub reference: &'a str,
    pub browser_hash: [u8; 32],
    pub username: &'a str,
    pub manual_email: Option<String>,
    pub issuer: &'a str,
}

pub async fn confirm(tx: &DatabaseTransaction, input: Confirmation<'_>) -> Result<Uuid, Error> {
    let authentication = load(tx, input.id, input.reference, input.browser_hash).await?;
    let profile = authentication.profile;
    let (email, verified) = match (profile.email, input.manual_email) {
        (Some(email), None) => (email, profile.email_verified),
        (None, Some(email)) => (email, false),
        _ => return Err(Error::MissingEmail),
    };
    eligible(tx, &profile.id, Some(&email)).await?;
    let pending = PendingSignup {
        subject: profile.id,
        email,
        verified,
        avatar: profile.avatar_url,
        tokens: authentication.tokens,
    };
    let changed = tx
        .execute_raw(statement(
            "UPDATE oauth_transactions SET preparation_digest=NULL,preparation_payload=NULL
         WHERE id=$1 AND expires_at>clock_timestamp()",
            [input.id.into()],
        ))
        .await
        .map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::InvalidPreparation);
    }
    let id = Uuid::new_v4();
    let timestamp = chrono::Utc::now().naive_utc();
    insert_signup_account(
        tx,
        id,
        input.username,
        input.issuer,
        super::SignupAccount {
            email: &pending.email,
            verified: pending.verified,
            avatar: pending.avatar.as_deref(),
        },
        timestamp,
        |error| browser_write_error(&error),
    )
    .await?;
    insert_signup_link(tx, id, "github", &pending, timestamp, |error| {
        browser_write_error(&error)
    })
    .await?;
    Ok(id)
}
