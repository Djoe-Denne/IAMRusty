//! One primary statement per view: the head, history and expiry clock share
//! a snapshot. A reservation without a journal row is not an available slot.

use std::collections::BTreeMap;

use iam_domain::entity::work_connection::{
    view::{ConnectionDetail, ConnectionSummary, HISTORY_LIMIT},
    Administration, Registration,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement};
use uuid::Uuid;

use super::{history, storage, WriteError};

async fn rows(
    writer: &DatabaseConnection,
    organization: Uuid,
    approved: &[&Registration],
    limit: usize,
) -> Result<Vec<QueryResult>, WriteError> {
    let limit = i64::try_from(limit).map_err(|_| WriteError::Unavailable)?;
    // A changed deployment must not offer a retired registration as free
    // under a different connection ID. Check all permanent reservation keys
    // in the same statement, without selecting another organization's data.
    let ids: Vec<_> = approved.iter().map(|r| r.connection_id).collect();
    let registrations: Vec<_> = approved.iter().map(|r| r.registration_id).collect();
    let authorities: Vec<_> = approved.iter().map(|r| r.authority_id).collect();
    let bindings: Vec<_> = approved
        .iter()
        .map(|r| r.authority_fingerprint.to_vec())
        .collect();
    let issuers: Vec<_> = approved
        .iter()
        .map(|r| r.issuer_fingerprint.to_vec())
        .collect();
    let slugs: Vec<_> = approved
        .iter()
        .map(|r| r.slug_fingerprint.to_vec())
        .collect();
    writer
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT c.connection_id,c.registration_id,c.authority_id,c.authority_hash,
                    c.issuer_hash,c.slug_hash,h.version,h.revision,h.operation_id,
                    h.test_id,h.activated,h.policy,h.receipt,h.checksum,
                    floor(extract(epoch FROM statement_timestamp()))::bigint AS seconds
             FROM unnest($2::uuid[], $3::uuid[], $4::uuid[], $5::bytea[], $6::bytea[], $7::bytea[])
                  AS a(id,registration,authority,binding,issuer,slug)
             LEFT JOIN iam_work_connections c ON c.organization_id=$1 AND c.connection_id=a.id
             LEFT JOIN LATERAL (
                 SELECT version,revision,operation_id,test_id,activated,policy,receipt,checksum
                 FROM iam_work_connection_history WHERE connection_id=c.connection_id
                 ORDER BY version DESC LIMIT $8
             ) h ON true
             WHERE c.connection_id IS NOT NULL OR EXISTS (
                 SELECT 1 FROM iam_work_connections r
                 WHERE r.connection_id=a.id OR r.registration_id=a.registration
                    OR r.authority_id=a.authority OR r.authority_hash=a.binding
                    OR r.issuer_hash=a.issuer OR r.slug_hash=a.slug
             )
             ORDER BY c.connection_id,h.version DESC",
            [
                organization.into(),
                ids.into(),
                registrations.into(),
                authorities.into(),
                bindings.into(),
                issuers.into(),
                slugs.into(),
                limit.into(),
            ],
        ))
        .await
        .map_err(storage)
}

fn checked(row: &QueryResult, registration: Registration) -> Result<history::Entry, WriteError> {
    if row
        .try_get::<Uuid>("", "registration_id")
        .map_err(storage)?
        != registration.registration_id
        || row.try_get::<Uuid>("", "authority_id").map_err(storage)? != registration.authority_id
    {
        return Err(WriteError::Unavailable);
    }
    for (column, expected) in [
        ("authority_hash", registration.authority_fingerprint),
        ("issuer_hash", registration.issuer_fingerprint),
        ("slug_hash", registration.slug_fingerprint),
    ] {
        if row.try_get::<Vec<u8>>("", column).map_err(storage)? != expected {
            return Err(WriteError::Unavailable);
        }
    }
    history::decode(row, registration)
}

pub(super) async fn list(
    writer: &DatabaseConnection,
    authorization: Administration<'_>,
    approved: &BTreeMap<Uuid, Registration>,
) -> Result<Vec<ConnectionSummary>, WriteError> {
    let organization = authorization.organization_id()?;
    let slots: Vec<_> = approved.values().collect();
    rows(writer, organization, &slots, 1)
        .await?
        .iter()
        .map(|row| {
            let id: Uuid = row.try_get("", "connection_id").map_err(storage)?;
            let registration = approved.get(&id).ok_or(WriteError::Unavailable)?;
            authorization.actor(*registration)?;
            let entry = checked(row, *registration)?;
            Ok(entry
                .policy
                .summary(row.try_get("", "seconds").map_err(storage)?))
        })
        .collect()
}

pub(super) async fn get(
    writer: &DatabaseConnection,
    authorization: Administration<'_>,
    registration: Registration,
) -> Result<Option<ConnectionDetail>, WriteError> {
    authorization.actor(registration)?;
    let records = rows(
        writer,
        registration.organization_id,
        &[&registration],
        HISTORY_LIMIT,
    )
    .await?;
    let Some((head, older)) = records.split_first() else {
        return Ok(None);
    };
    let entry = checked(head, registration)?;
    let connection = entry
        .policy
        .summary(head.try_get("", "seconds").map_err(storage)?);
    let mut history = Vec::with_capacity(records.len());
    for row in older.iter().rev() {
        let previous = checked(row, registration)?;
        history.push(previous.policy.history_entry(previous.receipt.audit.at));
    }
    history.push(entry.policy.history_entry(entry.receipt.audit.at));
    if history
        .windows(2)
        .any(|pair| pair[0].version + 1 != pair[1].version)
        || (history.len() < HISTORY_LIMIT && history[0].version != 1)
    {
        return Err(WriteError::Unavailable);
    }
    Ok(Some(ConnectionDetail {
        connection,
        // Only the application catalogue knows which versions are still approved.
        configuration_versions: Vec::new(),
        history,
    }))
}
