use iam_domain::entity::work_connection::{ApprovedSlot, EntryAdmission};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement, Value};
use uuid::Uuid;

use super::{
    history::{self, Lookup},
    lock_scope, storage, writer_time, SeaOrmWorkConnectionRepository, WriteError, CONNECTION_LOCK,
};

impl SeaOrmWorkConnectionRepository {
    /// Lock the live reference and pin the exact active policy for this slot.
    /// Use the caller's READ COMMITTED writer transaction so the locks
    /// survive until the browser state is committed.
    ///
    /// # Errors
    /// Reports storage failure and invalid authoritative policy state.
    pub async fn capture_entry_admission(
        tx: &DatabaseTransaction,
        slot: ApprovedSlot<'_>,
        digest: [u8; 32],
    ) -> Result<Option<EntryAdmission>, WriteError> {
        locked_admission(tx, slot, ReferenceKey::Digest(digest)).await
    }

    /// Recheck the same reference and policy inside the transaction that
    /// records a result or issues a session. Acquire the reference lock
    /// before the connection lock and hold both until commit.
    ///
    /// # Errors
    /// Reports storage failure and invalid authoritative policy state.
    pub async fn check_entry_admission(
        tx: &DatabaseTransaction,
        slot: ApprovedSlot<'_>,
        captured: EntryAdmission,
    ) -> Result<bool, WriteError> {
        if captured.policy.registration() != slot.registration {
            return Ok(false);
        }
        Ok(
            locked_admission(tx, slot, ReferenceKey::Id(captured.reference_id)).await?
                == Some(captured),
        )
    }
}

enum ReferenceKey {
    Id(Uuid),
    Digest([u8; 32]),
}

async fn locked_admission(
    tx: &DatabaseTransaction,
    slot: ApprovedSlot<'_>,
    key: ReferenceKey,
) -> Result<Option<EntryAdmission>, WriteError> {
    let (predicate, value): (&str, Value) = match key {
        ReferenceKey::Id(id) => ("id = $2", id.into()),
        ReferenceKey::Digest(digest) => ("digest = $2", digest.to_vec().into()),
    };
    let registration = slot.registration;
    let reference = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT id, expires_at, revoked_at IS NOT NULL AS revoked
                 FROM iam_work_signin_references WHERE organization_id = $1 AND {predicate}
                 FOR UPDATE"
            ),
            [registration.organization_id.into(), value],
        ))
        .await
        .map_err(storage)?;
    let Some(reference) = reference else {
        return Ok(None);
    };
    if reference.try_get::<bool>("", "revoked").map_err(storage)? {
        return Ok(None);
    }
    lock_scope(tx, CONNECTION_LOCK, registration.connection_id).await?;
    let expires_at: i64 = reference.try_get("", "expires_at").map_err(storage)?;
    if expires_at <= writer_time(tx).await? {
        return Ok(None);
    }
    let reference_id = reference.try_get("", "id").map_err(storage)?;
    Ok(history::load(tx, registration, Lookup::Current)
        .await?
        .and_then(|entry| entry.policy.admission(slot))
        .map(|policy| EntryAdmission {
            reference_id,
            policy,
        }))
}
