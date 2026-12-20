//! Intent, custody, owner grants and outbox have the same commit point.
use crate::repository::OrganizationReadRepositoryImpl;
use hive_application::ApplicationError;
use hive_domain::{port::custody::Selection, Organization};
use rustycog::core::error::DomainError;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

fn unavailable<T>(_: T) -> ApplicationError {
    ApplicationError::internal_error("Organization protection writer unavailable")
}

fn conflict() -> ApplicationError {
    ApplicationError::Domain(DomainError::business_rule_violation(
        "CREATION_INTENT_CONFLICT",
    ))
}

pub(super) async fn reserve(
    tx: &DatabaseTransaction,
    org: &Organization,
    issuer: &str,
    choice: Selection,
) -> Result<Option<Organization>, ApplicationError> {
    // A competing insert waits for the winner. A fresh statement can then
    // observe its committed receipt, including after a lost response.
    let values = [
        choice.intent.into(),
        issuer.to_owned().into(),
        org.owner_user_id.into(),
        org.name.clone().into(),
        org.slug.clone().into(),
        choice.mode.label().into(),
    ];
    let result = tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO hive_creation_intents (intent,issuer,principal,label,slug,choice,organization_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (intent) DO NOTHING",
        values.clone().into_iter().chain([org.id.into()]),
    )).await.map_err(unavailable)?;
    if result.rows_affected() == 1 {
        return Ok(None);
    }
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT o.id FROM hive_creation_intents i JOIN organizations o ON o.id=i.organization_id
         JOIN hive_custody c ON o.id=c.organization_id
         WHERE i.intent=$1 AND i.issuer=$2 AND i.principal=$3 AND i.label=$4 AND i.slug=$5
         AND i.choice=$6 AND o.owner_issuer=i.issuer AND o.owner_user_id=i.principal FOR SHARE OF o",
        values,
    )).await.map_err(unavailable)?.ok_or_else(conflict)?;
    let id: Uuid = row.try_get("", "id").map_err(unavailable)?;
    let saved = OrganizationReadRepositoryImpl::find_by_id_with_connection(tx, &id)
        .await?
        .ok_or_else(conflict)?;
    Ok(Some(saved))
}

pub(super) async fn initialize(
    tx: &DatabaseTransaction,
    org: &Organization,
    issuer: &str,
    choice: Selection,
) -> Result<(), ApplicationError> {
    let policy = serde_json::json!({"mode":choice.mode,"phase":"setup_required","active":null});
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO hive_custody (organization_id, policy) VALUES ($1,$2)",
        [org.id.into(), policy.into()],
    ))
    .await
    .map_err(unavailable)?;
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO hive_custody_audit (organization_id,actor_issuer,actor_id,operation,outcome)
         VALUES ($1,$2,$3,'created','setup_required')",
        [
            org.id.into(),
            issuer.to_owned().into(),
            org.owner_user_id.into(),
        ],
    ))
    .await
    .map_err(unavailable)?;
    Ok(())
}
