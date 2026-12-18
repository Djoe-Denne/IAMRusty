use super::super::statement;
use super::{storage, BrowserLinkStart, Context, Error};
use crate::repository::user_read::github_linked;
use chrono::{DateTime, Duration, Utc};
use iam_domain::entity::oauth_transaction::{
    hash_oauth_bytes, ConsumedOAuthTransaction, OAuthOperation,
};
use sea_orm::{ConnectionTrait, FromQueryResult};
use uuid::Uuid;

#[derive(FromQueryResult)]
pub(super) struct Attempt {
    pub id: Uuid,
    pub transaction_id: Option<Uuid>,
    pub flow_hash: Vec<u8>,
    pub status: String,
    pub expires_at: DateTime<Utc>,
    pub preparation_digest: Option<Vec<u8>>,
    pub preparation_payload: Option<Vec<u8>>,
    pub failure: Option<String>,
    pub provider: String,
    pub work_admission: Option<String>,
}

pub(super) async fn start(context: &Context) -> Result<BrowserLinkStart, Error> {
    if github_linked(&context.tx, context.user_id)
        .await
        .map_err(storage)?
    {
        return Err(Error::ProviderAlreadyLinked);
    }
    create(context, "github", None).await
}

pub(super) async fn create(
    context: &Context,
    provider: &str,
    admission: Option<String>,
) -> Result<BrowserLinkStart, Error> {
    super::session::invalidate(context).await?;
    let id = Uuid::new_v4();
    let now = Utc::now();
    let expires = (now + Duration::minutes(10))
        .min(context.session.expires_at)
        .min(context.session.idle_expires_at);
    context.tx.execute_raw(statement(
        "INSERT INTO iam_browser_link_attempts
         (id,issuer,user_id,session_reference_hash,auth_epoch,flow_hash,status,created_at,expires_at,
          provider,work_admission)
         VALUES ($1,$2,$3,$4,$5,$6,'pending',$7,$8,$9,$10)",
        vec![id.into(), context.session.issuer.clone().into(), context.user_id.into(),
            context.session.reference_hash.clone().into(), context.session.auth_epoch.clone().into(),
            hash_oauth_bytes(id.as_bytes()).to_vec().into(), now.into(), expires.into(),
            provider.into(), admission.into()],
    )).await.map_err(storage)?;
    Ok(BrowserLinkStart {
        attempt_id: id,
        user_id: context.user_id,
    })
}

async fn load(context: &Context) -> Result<Attempt, Error> {
    Attempt::find_by_statement(statement(
        "SELECT id,transaction_id,flow_hash,status,expires_at,preparation_digest,preparation_payload,failure,
                provider,work_admission
         FROM iam_browser_link_attempts WHERE session_reference_hash=$1 AND user_id=$2
         AND auth_epoch=$3 AND issuer=$4 AND status IN ('pending','ready','failed')
         AND expires_at>clock_timestamp() FOR UPDATE",
        vec![context.session.reference_hash.clone().into(), context.user_id.into(),
            context.session.auth_epoch.clone().into(), context.session.issuer.clone().into()],
    )).one(&context.tx).await.map_err(storage)?.ok_or(Error::FlowUnavailable)
}

pub(super) async fn bind(
    context: &Context,
    start: &BrowserLinkStart,
    state_hash: [u8; 32],
) -> Result<(), Error> {
    let attempt = load(context).await?;
    // Account ownership is independent of the attempt identifier.
    if start.user_id != context.user_id {
        return Err(Error::FlowUnavailable);
    }
    if attempt.id != start.attempt_id
        || attempt.status != "pending"
        || attempt.transaction_id.is_some()
    {
        return Err(Error::FlowUnavailable);
    }
    let row = context
        .tx
        .query_one_raw(statement(
            "SELECT id,expires_at FROM oauth_transactions WHERE state_hash=$1 AND provider=$3
         AND operation='link' AND target_user_id=$2 AND browser_flow_hash IS NULL
         AND consumed_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE",
            vec![
                state_hash.to_vec().into(),
                context.user_id.into(),
                attempt.provider.into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::FlowUnavailable)?;
    let id: Uuid = row.try_get("", "id").map_err(storage)?;
    let changed = context
        .tx
        .execute_raw(statement(
            "UPDATE oauth_transactions SET browser_flow_hash=$2 WHERE id=$1
         AND browser_flow_hash IS NULL AND consumed_at IS NULL AND expires_at>clock_timestamp()",
            vec![id.into(), attempt.flow_hash.into()],
        ))
        .await
        .map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    let changed = context
        .tx
        .execute_raw(statement(
            "UPDATE iam_browser_link_attempts SET transaction_id=$2,expires_at=LEAST(expires_at,$3)
         WHERE id=$1 AND status='pending' AND expires_at>clock_timestamp()",
            vec![
                attempt.id.into(),
                id.into(),
                row.try_get::<DateTime<Utc>>("", "expires_at")
                    .map_err(storage)?
                    .into(),
            ],
        ))
        .await
        .map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}

async fn oauth_binding(
    context: &Context,
    provider: &str,
    id: Uuid,
    browser_hash: [u8; 32],
) -> Result<(), Error> {
    context
        .tx
        .query_one_raw(statement(
            "SELECT 1 FROM oauth_transactions WHERE id=$1 AND provider=$4 AND operation='link'
         AND target_user_id=$2 AND browser_nonce_hash=$3 AND consumed_at IS NOT NULL
         AND expires_at>clock_timestamp() FOR UPDATE",
            vec![
                id.into(),
                context.user_id.into(),
                browser_hash.to_vec().into(),
                provider.into(),
            ],
        ))
        .await
        .map_err(storage)?
        .ok_or(Error::FlowUnavailable)?;
    Ok(())
}

pub(super) async fn callback(
    context: &Context,
    consumed: &ConsumedOAuthTransaction,
    browser_hash: [u8; 32],
) -> Result<Attempt, Error> {
    if consumed.operation()
        != &(OAuthOperation::Link {
            user_id: context.user_id,
        })
    {
        return Err(Error::FlowUnavailable);
    }
    let attempt = load(context).await?;
    if attempt.provider != consumed.provider().as_str()
        || attempt.status != "pending"
        || attempt.transaction_id != Some(consumed.id())
        || consumed
            .browser_flow_hash()
            .is_none_or(|hash| hash.as_slice() != attempt.flow_hash.as_slice())
    {
        return Err(Error::FlowUnavailable);
    }
    oauth_binding(context, &attempt.provider, consumed.id(), browser_hash).await?;
    Ok(attempt)
}

pub(super) async fn ready(
    context: &Context,
    browser_hash: [u8; 32],
    work: bool,
) -> Result<Attempt, Error> {
    let attempt = load(context).await?;
    if attempt.work_admission.is_some() != work {
        return Err(Error::FlowUnavailable);
    }
    oauth_binding(
        context,
        &attempt.provider,
        attempt.transaction_id.ok_or(Error::FlowUnavailable)?,
        browser_hash,
    )
    .await?;
    if attempt.status == "failed" {
        return Err(match attempt.failure.as_deref() {
            Some("provider_already_linked") => Error::ProviderAlreadyLinked,
            Some("provider_email_conflict") => Error::ProviderEmailConflict,
            _ => Error::Unavailable,
        });
    }
    if attempt.status != "ready" {
        return Err(Error::FlowUnavailable);
    }
    Ok(attempt)
}

pub(super) async fn fail(context: &Context, id: Uuid, error: &Error) -> Result<(), Error> {
    let code = match error {
        Error::ProviderAlreadyLinked => "provider_already_linked",
        Error::ProviderEmailConflict => "provider_email_conflict",
        _ => return Err(Error::InvalidRequest),
    };
    let changed = context
        .tx
        .execute_raw(statement(
            "UPDATE iam_browser_link_attempts SET status='failed',failure=$2
         WHERE id=$1 AND status='pending' AND expires_at>clock_timestamp()",
            vec![id.into(), code.into()],
        ))
        .await
        .map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}

pub(super) async fn consume(context: &Context, id: Uuid) -> Result<(), Error> {
    let changed = context.tx.execute_raw(statement(
        "UPDATE iam_browser_link_attempts SET status='consumed',preparation_digest=NULL,preparation_payload=NULL
         WHERE id=$1 AND status='ready' AND expires_at>clock_timestamp()",
        vec![id.into()],
    )).await.map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}
