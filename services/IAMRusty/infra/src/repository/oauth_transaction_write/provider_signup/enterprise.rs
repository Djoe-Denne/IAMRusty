//! Identity-only preparation. No OAuth token type is accepted or serialized.
use super::{
    browser::browser_write_error, hash_oauth_bytes, insert_signup_account, preparation, statement,
    Error as SignupError, SignupAccount,
};
use iam_domain::{
    entity::{oauth_transaction::ConsumedOAuthTransaction, provider::Provider},
    port::browser_session::{
        BrowserSessionError as Error, EnterpriseSignupProfile as Profile, EnterpriseSignupResult,
    },
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr};
use uuid::Uuid;
use zeroize::Zeroizing;

const PURPOSE: &[u8] = b"oodhive/iam/browser-enterprise-signup/aead/v1";

fn key(reference: &str, id: Uuid) -> Result<Zeroizing<[u8; 32]>, Error> {
    preparation::derive_key(reference, id, PURPOSE).map_err(|error| match error {
        preparation::PreparationError::InvalidBinding => Error::FlowUnavailable,
        preparation::PreparationError::Unavailable => Error::Unavailable,
    })
}

fn storage(_: DbErr) -> Error {
    Error::Unavailable
}

async fn eligible(
    tx: &DatabaseTransaction,
    provider: &Provider,
    subject: &str,
    email: Option<&str>,
) -> Result<(), Error> {
    let row = tx.query_one_raw(statement(
        "SELECT EXISTS(SELECT 1 FROM provider_tokens WHERE provider=$1 AND provider_user_id=$2) AS linked,
         EXISTS(SELECT 1 FROM user_emails WHERE email=$3) AS occupied",
        [provider.as_str().into(), subject.into(), email.map(str::to_owned).into()],
    )).await.map_err(storage)?.ok_or(Error::Unavailable)?;
    if row.try_get::<bool>("", "linked").map_err(storage)? {
        return Err(Error::ProviderSignInRequired);
    }
    if row.try_get::<bool>("", "occupied").map_err(storage)? {
        return Err(Error::ExistingAccount);
    }
    Ok(())
}

pub async fn stage(
    tx: &DatabaseTransaction,
    consumed: &ConsumedOAuthTransaction,
    reference: &str,
    result: EnterpriseSignupResult,
) -> Result<&'static str, Error> {
    let profile = match result {
        EnterpriseSignupResult::Cancelled => return Ok("cancelled"),
        EnterpriseSignupResult::Rejected => return Ok("rejected"),
        EnterpriseSignupResult::Unavailable => return Ok("unavailable"),
        EnterpriseSignupResult::Authenticated(profile) => profile,
    };
    if profile.subject.trim().is_empty() || profile.subject.len() > 255 {
        return Ok("rejected");
    }
    match eligible(
        tx,
        consumed.provider(),
        &profile.subject,
        profile.email.as_deref(),
    )
    .await
    {
        Err(Error::ProviderSignInRequired) => return Ok("linked"),
        Err(Error::ExistingAccount) => return Ok("occupied"),
        other => other?,
    }
    let id = consumed.id();
    let key = key(reference, id)?;
    let payload = preparation::seal(key.as_ref(), id, &profile).map_err(|_| Error::Unavailable)?;
    if payload.len() > 65_536 {
        return Ok("rejected");
    }
    let changed = tx
        .execute_raw(statement(
            "UPDATE oauth_transactions SET preparation_digest=$2,preparation_payload=$3
         WHERE id=$1 AND operation='signup' AND provider=$4 AND consumed_at IS NOT NULL
         AND preparation_digest IS NULL AND expires_at>clock_timestamp()",
            [
                id.into(),
                hash_oauth_bytes(key.as_ref()).to_vec().into(),
                payload.into(),
                consumed.provider().as_str().into(),
            ],
        ))
        .await
        .map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok("ready")
}

/// Caller holds the transaction lock and has checked both browser bindings.
pub async fn load(
    tx: &DatabaseTransaction,
    id: Uuid,
    reference: &str,
    provider: &Provider,
) -> Result<Profile, Error> {
    let key = key(reference, id)?;
    let row = tx
        .query_one_raw(statement(
            "SELECT preparation_payload FROM oauth_transactions WHERE id=$1
         AND preparation_digest=$2 AND provider=$3 AND operation='signup'
         AND consumed_at IS NOT NULL AND expires_at>clock_timestamp()",
            [
                id.into(),
                hash_oauth_bytes(key.as_ref()).to_vec().into(),
                provider.as_str().into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::FlowUnavailable)?;
    let payload: Vec<u8> = row.try_get("", "preparation_payload").map_err(storage)?;
    let profile: Profile =
        preparation::open(key.as_ref(), id, &payload).map_err(|_| Error::FlowUnavailable)?;
    eligible(tx, provider, &profile.subject, profile.email.as_deref()).await?;
    Ok(profile)
}

const fn account_error(error: &SignupError) -> Error {
    match error {
        SignupError::Linked => Error::ProviderSignInRequired,
        SignupError::Occupied => Error::ExistingAccount,
        SignupError::InvalidUsername => Error::UsernameTaken,
        _ => Error::Unavailable,
    }
}

fn primary(profile: &Profile, manual_email: Option<String>) -> Result<(String, bool), Error> {
    match (&profile.email, manual_email) {
        (Some(email), None) => Ok((email.clone(), profile.email_verified)),
        (None, Some(email)) if !email.trim().is_empty() => Ok((email, false)),
        _ => Err(Error::InvalidRequest),
    }
}

pub async fn create_account(
    tx: &DatabaseTransaction,
    issuer: &str,
    provider: &Provider,
    connection: Uuid,
    profile: Profile,
    username: &str,
    manual_email: Option<String>,
) -> Result<Uuid, Error> {
    let (email, verified) = primary(&profile, manual_email)?;
    if profile.email.is_none() {
        eligible(tx, provider, &profile.subject, Some(&email)).await?;
    }
    let user = Uuid::new_v4();
    insert_signup_account(
        tx,
        user,
        username,
        issuer,
        SignupAccount {
            email: &email,
            verified,
            avatar: None,
        },
        chrono::Utc::now().naive_utc(),
        |error| browser_write_error(&error),
    )
    .await
    .map_err(|error| account_error(&error))?;
    tx.execute_raw(statement(
        "INSERT INTO provider_tokens (user_id,provider,provider_user_id,work_connection_id)
         VALUES ($1,$2,$3,$4)",
        [
            user.into(),
            provider.as_str().into(),
            profile.subject.into(),
            connection.into(),
        ],
    ))
    .await
    .map_err(|error| account_error(&browser_write_error(&error)))?;
    Ok(user)
}
