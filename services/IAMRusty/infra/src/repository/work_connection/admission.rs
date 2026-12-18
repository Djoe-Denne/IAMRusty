use iam_domain::{
    entity::work_connection::{ApprovedSlot, EntryAdmission, Policy, Refusal},
    port::repository::work_connection::VisibleWorkConnection,
};
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, Statement, TransactionTrait, Value,
};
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
        Ok(locked_admission(tx, slot, ReferenceKey::Digest(digest))
            .await?
            .map(|(admission, _)| admission))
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
        Ok(Self::admitted_policy(tx, slot, captured).await?.is_some())
    }

    pub(crate) async fn admitted_policy(
        tx: &DatabaseTransaction,
        slot: ApprovedSlot<'_>,
        captured: EntryAdmission,
    ) -> Result<Option<Policy>, WriteError> {
        if captured.policy.registration() != slot.registration {
            return Ok(None);
        }
        Ok(
            locked_admission(tx, slot, ReferenceKey::Id(captured.reference_id))
                .await?
                .filter(|(admission, _)| *admission == captured)
                .map(|(_, policy)| policy),
        )
    }

    pub(super) async fn entry_choices(
        &self,
        organization: Uuid,
        digest: [u8; 32],
        slots: &[ApprovedSlot<'_>],
    ) -> Result<Vec<VisibleWorkConnection>, WriteError> {
        if slots
            .iter()
            .any(|slot| slot.registration.organization_id != organization)
            || slots.windows(2).any(|pair| {
                pair[0].registration.connection_id >= pair[1].registration.connection_id
            })
        {
            return Err(Refusal::WrongRegistration.into());
        }
        let tx = self.writer.begin().await.map_err(storage)?;
        tx.execute_unprepared(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
             SET LOCAL lock_timeout = '2000ms'; SET LOCAL statement_timeout = '2500ms'",
        )
        .await
        .map_err(storage)?;
        let Some(reference) =
            lock_reference(&tx, organization, ReferenceKey::Digest(digest)).await?
        else {
            return Ok(Vec::new());
        };
        let mut choices = Vec::new();
        for &slot in slots {
            let registration = slot.registration;
            lock_scope(&tx, CONNECTION_LOCK, registration.connection_id).await?;
            if let Some(entry) = history::load(&tx, registration, Lookup::Current).await? {
                if let (Some(_), Some(active)) =
                    (entry.policy.admission(slot), entry.policy.active())
                {
                    choices.push(VisibleWorkConnection {
                        connection_id: registration.connection_id,
                        label: active.label().to_owned(),
                        // Only the application catalogue knows the registered callback set.
                        signup_available: false,
                    });
                }
            }
        }
        if reference.expires_at <= writer_time(&tx).await? {
            choices.clear();
        }
        tx.commit().await.map_err(storage)?;
        Ok(choices)
    }
}

enum ReferenceKey {
    Id(Uuid),
    Digest([u8; 32]),
}

struct LockedReference {
    id: Uuid,
    expires_at: i64,
}

async fn locked_admission(
    tx: &DatabaseTransaction,
    slot: ApprovedSlot<'_>,
    key: ReferenceKey,
) -> Result<Option<(EntryAdmission, Policy)>, WriteError> {
    let registration = slot.registration;
    let Some(reference) = lock_reference(tx, registration.organization_id, key).await? else {
        return Ok(None);
    };
    lock_scope(tx, CONNECTION_LOCK, registration.connection_id).await?;
    if reference.expires_at <= writer_time(tx).await? {
        return Ok(None);
    }
    let Some(entry) = history::load(tx, registration, Lookup::Current).await? else {
        return Ok(None);
    };
    Ok(entry.policy.admission(slot).map(|policy| {
        (
            EntryAdmission {
                reference_id: reference.id,
                policy,
            },
            entry.policy,
        )
    }))
}

async fn lock_reference(
    tx: &DatabaseTransaction,
    organization: Uuid,
    key: ReferenceKey,
) -> Result<Option<LockedReference>, WriteError> {
    let (predicate, value): (&str, Value) = match key {
        ReferenceKey::Id(id) => ("id = $2", id.into()),
        ReferenceKey::Digest(digest) => ("digest = $2", digest.to_vec().into()),
    };
    let reference = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT id, expires_at, revoked_at IS NOT NULL AS revoked
                 FROM iam_work_signin_references WHERE organization_id = $1 AND {predicate}
                 FOR UPDATE"
            ),
            [organization.into(), value],
        ))
        .await
        .map_err(storage)?;
    let Some(reference) = reference else {
        return Ok(None);
    };
    if reference.try_get::<bool>("", "revoked").map_err(storage)? {
        return Ok(None);
    }
    Ok(Some(LockedReference {
        id: reference.try_get("", "id").map_err(storage)?,
        expires_at: reference.try_get("", "expires_at").map_err(storage)?,
    }))
}
