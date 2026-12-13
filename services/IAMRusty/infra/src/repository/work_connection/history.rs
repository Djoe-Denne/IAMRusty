//! Append-only snapshots. The operation key and the policy version identify
//! the same committed row, so a failed insert cannot leave a receipt behind.

use iam_domain::entity::work_connection::{Fact, Policy, Receipt, Refusal, Registration};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, QueryResult, Statement};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{number, storage, WriteError};

pub(super) struct Entry {
    pub policy: Policy,
    pub receipt: Receipt,
}

pub(super) enum Lookup {
    Current,
    /// Global uniqueness is checked on writes, never exposed by status reads.
    Operation(Uuid),
    ScopedReceipt(Uuid),
    Activation(u64),
}

fn checksum(policy: &str, receipt: &str) -> Vec<u8> {
    // Encoded JSON never contains a literal NUL.
    Sha256::new()
        .chain_update(policy.as_bytes())
        .chain_update([0])
        .chain_update(receipt.as_bytes())
        .finalize()
        .to_vec()
}

const fn started(fact: Fact) -> Option<Uuid> {
    match fact {
        Fact::TestStarted { test_id, .. } => Some(test_id),
        _ => None,
    }
}

pub(super) fn decode(row: &QueryResult, registration: Registration) -> Result<Entry, WriteError> {
    if row.try_get::<Uuid>("", "connection_id").map_err(storage)? != registration.connection_id {
        return Err(Refusal::OperationConflict.into());
    }
    let policy: String = row.try_get("", "policy").map_err(storage)?;
    let receipt: String = row.try_get("", "receipt").map_err(storage)?;
    let recorded: Vec<u8> = row.try_get("", "checksum").map_err(storage)?;
    if recorded != checksum(&policy, &receipt) {
        return Err(WriteError::Unavailable);
    }
    let policy: Policy = serde_json::from_str(&policy).map_err(|_| WriteError::Unavailable)?;
    let receipt: Receipt = serde_json::from_str(&receipt).map_err(|_| WriteError::Unavailable)?;
    let audit = receipt.audit;
    if !policy.matches_record(registration, &receipt)
        || row.try_get::<Uuid>("", "operation_id").map_err(storage)? != audit.operation_id
        || row.try_get::<i64>("", "version").map_err(storage)? != number(audit.version)?
        || row.try_get::<i64>("", "revision").map_err(storage)? != number(audit.revision)?
        || row.try_get::<bool>("", "activated").map_err(storage)? != (audit.fact == Fact::Enabled)
        || row
            .try_get::<Option<Uuid>>("", "test_id")
            .map_err(storage)?
            != started(audit.fact)
    {
        return Err(WriteError::Unavailable);
    }
    Ok(Entry { policy, receipt })
}

pub(super) async fn load(
    tx: &DatabaseTransaction,
    registration: Registration,
    lookup: Lookup,
) -> Result<Option<Entry>, WriteError> {
    let id = registration.connection_id;
    let (predicate, values): (&str, Vec<sea_orm::Value>) = match lookup {
        Lookup::Current => (
            "connection_id=$1 ORDER BY version DESC LIMIT 1",
            vec![id.into()],
        ),
        Lookup::Operation(operation) => ("operation_id=$1", vec![operation.into()]),
        Lookup::ScopedReceipt(operation) => (
            "connection_id=$1 AND operation_id=$2",
            vec![id.into(), operation.into()],
        ),
        Lookup::Activation(revision) => (
            "connection_id=$1 AND revision=$2 AND activated ORDER BY version DESC LIMIT 1",
            vec![id.into(), number(revision)?.into()],
        ),
    };
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT connection_id, version, revision, operation_id, test_id, activated,
                        policy, receipt, checksum FROM iam_work_connection_history WHERE {predicate}"
            ),
            values,
        ))
        .await
        .map_err(storage)?;
    row.as_ref()
        .map(|row| decode(row, registration))
        .transpose()
}

async fn pin_material(
    tx: &DatabaseTransaction,
    connection: Uuid,
    policy: &Policy,
) -> Result<(), WriteError> {
    let (version, material) = policy.configuration();
    let version = number(version)?;
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iam_work_connection_materials(connection_id,configuration_version,material)
             VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
            [connection.into(), version.into(), material.to_vec().into()],
        ))
        .await
        .map_err(storage)?;
    if inserted.rows_affected() == 0 {
        let matched = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM iam_work_connection_materials
                 WHERE connection_id=$1 AND configuration_version=$2 AND material=$3",
                [connection.into(), version.into(), material.to_vec().into()],
            ))
            .await
            .map_err(storage)?;
        if matched.is_none() {
            return Err(Refusal::InvalidConfiguration.into());
        }
    }
    Ok(())
}

pub(super) async fn append(
    tx: &DatabaseTransaction,
    policy: &Policy,
    receipt: &Receipt,
) -> Result<(), WriteError> {
    let audit = receipt.audit;
    pin_material(tx, audit.connection_id, policy).await?;
    let state = serde_json::to_string(policy).map_err(|_| WriteError::Unavailable)?;
    let record = serde_json::to_string(receipt).map_err(|_| WriteError::Unavailable)?;
    let digest = checksum(&state, &record);
    let result = tx
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iam_work_connection_history
             (connection_id,version,revision,operation_id,test_id,activated,policy,receipt,checksum)
             SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9
             WHERE COALESCE((SELECT MAX(version) FROM iam_work_connection_history
                             WHERE connection_id=$1),0) = $2::bigint - 1",
            [
                audit.connection_id.into(),
                number(audit.version)?.into(),
                number(audit.revision)?.into(),
                audit.operation_id.into(),
                started(audit.fact).into(),
                (audit.fact == Fact::Enabled).into(),
                state.into(),
                record.into(),
                digest.into(),
            ],
        ))
        .await
        .map_err(storage)?;
    if result.rows_affected() != 1 {
        return Err(Refusal::StaleVersion.into());
    }
    Ok(())
}
