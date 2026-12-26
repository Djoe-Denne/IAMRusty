use super::super::statement;
use super::{storage, Context, Error};
use iam_domain::port::browser_session::ProviderAuthentication;
use sea_orm::{ConnectionTrait, DbErr, RuntimeErr};
use uuid::Uuid;

pub(super) async fn check(
    context: &Context,
    authentication: &ProviderAuthentication,
) -> Result<(), Error> {
    if authentication.profile.id.trim().is_empty() {
        return Err(Error::InvalidRequest);
    }
    let row = context
        .tx
        .query_one_raw(statement(
            "SELECT EXISTS(SELECT 1 FROM provider_tokens WHERE provider='github'
             AND (user_id=$1 OR provider_user_id=$2)) AS linked,
         EXISTS(SELECT 1 FROM user_emails WHERE email=$3 AND user_id<>$1) AS email_conflict",
            vec![
                context.user_id.into(),
                authentication.profile.id.clone().into(),
                authentication.profile.email.clone().into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::Unavailable)?;
    if row.try_get::<bool>("", "linked").map_err(storage)? {
        return Err(Error::ProviderAlreadyLinked);
    }
    if row.try_get::<bool>("", "email_conflict").map_err(storage)? {
        return Err(Error::ProviderEmailConflict);
    }
    Ok(())
}

fn write_error(error: &DbErr) -> Error {
    if let DbErr::Exec(RuntimeErr::SqlxError(error)) | DbErr::Query(RuntimeErr::SqlxError(error)) =
        error
    {
        if let Some(error) = error.as_database_error() {
            if error.code().as_deref() == Some("23505") {
                return match error.constraint() {
                    Some(
                        "idx_provider_tokens_provider_user_unique"
                        | "idx_work_link_account_connection",
                    ) => Error::ProviderAlreadyLinked,
                    Some("idx_user_emails_email_unique") => Error::ProviderEmailConflict,
                    _ => Error::Unavailable,
                };
            }
        }
    }
    Error::Unavailable
}

pub(super) async fn check_work(
    context: &Context,
    provider: &str,
    subject: &str,
) -> Result<(), Error> {
    if subject.is_empty() || subject.len() > 255 {
        return Err(Error::InvalidRequest);
    }
    let linked = context
        .tx
        .query_one_raw(statement(
            "SELECT 1 FROM provider_tokens
         WHERE provider=$1 AND (user_id=$2 OR provider_user_id=$3) LIMIT 1",
            vec![provider.into(), context.user_id.into(), subject.into()],
        ))
        .await
        .map_err(storage)?;
    if linked.is_some() {
        return Err(Error::ProviderAlreadyLinked);
    }
    Ok(())
}

pub(super) async fn insert_work(
    context: &Context,
    provider: &str,
    subject: String,
    connection: Uuid,
) -> Result<(), Error> {
    context
        .tx
        .execute_raw(statement(
            "INSERT INTO provider_tokens (user_id, provider, provider_user_id, work_connection_id)
         VALUES ($1, $2, $3, $4)",
            vec![
                context.user_id.into(),
                provider.into(),
                subject.into(),
                connection.into(),
            ],
        ))
        .await
        .map_err(|error| write_error(&error))?;
    Ok(())
}

pub(super) async fn insert(
    context: &Context,
    authentication: ProviderAuthentication,
) -> Result<(), Error> {
    check(context, &authentication).await?;
    let now = chrono::Utc::now().naive_utc();
    if let Some(email) = authentication
        .profile
        .email
        .filter(|email| !email.trim().is_empty())
    {
        insert_email(context, email, authentication.profile.email_verified, now).await?;
    }
    let (sealed_access, sealed_refresh) = crate::repository::token_cipher::seal_token_pair(
        context.user_id,
        "github",
        &authentication.tokens.access_token,
        authentication.tokens.refresh_token.as_deref(),
    )
    .map_err(|error| write_error(&error))?;
    context.tx.execute_raw(statement(
        "INSERT INTO provider_tokens
         (user_id,provider,provider_user_id,access_token,refresh_token,expires_in,created_at,updated_at)
         VALUES ($1,'github',$2,$3,$4,$5,$6,$6)",
        vec![context.user_id.into(), authentication.profile.id.into(),
            sealed_access.into(), sealed_refresh.into(),
            authentication.tokens.expires_in.map(|value| i32::try_from(value).unwrap_or(i32::MAX)).into(),
            now.into()],
    )).await.map_err(|error| write_error(&error))?;
    Ok(())
}

async fn insert_email(
    context: &Context,
    email: String,
    verified: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Error> {
    let existing = context
        .tx
        .query_one_raw(statement(
            "SELECT user_id FROM user_emails WHERE email=$1",
            vec![email.clone().into()],
        ))
        .await
        .map_err(storage)?;
    if let Some(row) = existing {
        if row.try_get::<Uuid>("", "user_id").map_err(storage)? != context.user_id {
            return Err(Error::ProviderEmailConflict);
        }
        // Same-account verification and primary metadata remain exactly as stored.
        return Ok(());
    }
    // A racing owner must hit the unique constraint, never become a skipped insert.
    context.tx.execute_raw(statement(
        "INSERT INTO user_emails (id,user_id,email,is_primary,is_verified,created_at,updated_at)
         VALUES ($1,$2,$3,FALSE,$4,$5,$5)",
        vec![Uuid::new_v4().into(), context.user_id.into(), email.into(), verified.into(), now.into()],
    )).await.map_err(|error| write_error(&error))?;
    Ok(())
}
