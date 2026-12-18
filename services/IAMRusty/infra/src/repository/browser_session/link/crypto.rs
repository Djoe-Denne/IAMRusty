use super::super::{preparation, statement};
use super::attempt::Attempt;
use super::{storage, Context, Error};
use iam_domain::entity::oauth_transaction::hash_oauth_bytes;
use sea_orm::ConnectionTrait;
use serde::{de::DeserializeOwned, Serialize};
use uuid::Uuid;

const PURPOSE: &[u8] = b"oodhive/iam/browser-github-link/aead/v1";
const WORK_PURPOSE: &[u8] = b"oodhive/iam/browser-work-link/aead/v1";

const fn purpose(attempt: &Attempt) -> &'static [u8] {
    if attempt.work_admission.is_some() {
        WORK_PURPOSE
    } else {
        PURPOSE
    }
}

pub(super) async fn prepare<T: Serialize + Sync>(
    context: &Context,
    attempt: &Attempt,
    reference: &str,
    transaction: Uuid,
    authentication: &T,
) -> Result<(), Error> {
    let key = preparation::derive_key(reference, transaction, purpose(attempt))
        .map_err(|_| Error::Unavailable)?;
    let sealed = preparation::seal(key.as_ref(), transaction, authentication)
        .map_err(|_| Error::Unavailable)?;
    if sealed.len() > 65_536 {
        return Err(Error::Unavailable);
    }
    let changed = context.tx.execute_raw(statement(
        "UPDATE iam_browser_link_attempts SET status='ready',preparation_digest=$2,preparation_payload=$3
         WHERE id=$1 AND transaction_id=$4 AND status='pending' AND expires_at>clock_timestamp()",
        vec![attempt.id.into(), hash_oauth_bytes(key.as_ref()).to_vec().into(), sealed.into(), transaction.into()],
    )).await.map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    Ok(())
}

pub(super) fn open<T: DeserializeOwned>(attempt: &Attempt, reference: &str) -> Result<T, Error> {
    let transaction = attempt.transaction_id.ok_or(Error::FlowUnavailable)?;
    let key = preparation::derive_key(reference, transaction, purpose(attempt))
        .map_err(|_| Error::Unavailable)?;
    let digest = attempt
        .preparation_digest
        .as_deref()
        .ok_or(Error::FlowUnavailable)?;
    let expected = hash_oauth_bytes(key.as_ref());
    if digest.len() != expected.len()
        || digest
            .iter()
            .zip(expected)
            .fold(0_u8, |diff, (left, right)| diff | (*left ^ right))
            != 0
    {
        return Err(Error::FlowUnavailable);
    }
    preparation::open(
        key.as_ref(),
        transaction,
        attempt
            .preparation_payload
            .as_deref()
            .ok_or(Error::FlowUnavailable)?,
    )
    .map_err(|_| Error::Unavailable)
}
