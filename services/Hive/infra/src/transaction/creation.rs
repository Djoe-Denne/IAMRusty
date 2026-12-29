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
    let intent_row = tx
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT organization_id FROM hive_creation_intents
             WHERE intent=$1 AND issuer=$2 AND principal=$3 AND label=$4 AND slug=$5 AND choice=$6",
            values.clone(),
        ))
        .await
        .map_err(unavailable)?
        .ok_or_else(conflict)?;
    let existing_id: Uuid = intent_row
        .try_get("", "organization_id")
        .map_err(unavailable)?;
    if existing_id != org.id {
        let scope = existing_id.to_string();
        let scope_row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('app.current_org_id', $1, true) AS tenant_scope",
                [scope.as_str().into()],
            ))
            .await
            .map_err(unavailable)?
            .ok_or_else(conflict)?;
        let installed: String = scope_row.try_get("", "tenant_scope").map_err(unavailable)?;
        if installed != scope {
            return Err(conflict());
        }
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

#[cfg(test)]
mod tests {
    use super::reserve;
    use hive_domain::{
        port::custody::{Mode, Selection},
        Organization,
    };
    use sea_orm::{DbBackend, MockDatabase, MockExecResult, TransactionTrait as _};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[tokio::test]
    async fn reserve_switches_rls_org_scope_on_idempotent_retry(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let retry_org = Organization::new("Acme".into(), "acme".into(), None, Uuid::new_v4())?;
        let existing_id = Uuid::new_v4();
        let org_row = crate::repository::entity::organizations::Model {
            id: existing_id,
            name: retry_org.name.clone(),
            slug: retry_org.slug.clone(),
            description: None,
            avatar_url: None,
            owner_user_id: retry_org.owner_user_id,
            owner_issuer: Some("https://iam.test".into()),
            settings: serde_json::json!({}),
            signing_profile_id: None,
            signing_status: Some("active".into()),
            archived_at: None,
            archived_by_user_id: None,
            archived_by_issuer: None,
            owner_erased: false,
            created_at: retry_org.created_at,
            updated_at: retry_org.updated_at,
        };
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_exec_results([MockExecResult {
                last_insert_id: 0,
                rows_affected: 0,
            }])
            .append_query_results([vec![BTreeMap::from([(
                "organization_id".to_owned(),
                sea_orm::Value::from(existing_id),
            )])]])
            .append_query_results([vec![BTreeMap::from([(
                "tenant_scope".to_owned(),
                sea_orm::Value::from(existing_id.to_string()),
            )])]])
            .append_query_results([vec![BTreeMap::from([(
                "id".to_owned(),
                sea_orm::Value::from(existing_id),
            )])]])
            .append_query_results([vec![org_row]])
            .into_connection();
        let txn = db.begin().await?;
        let recovered = reserve(
            &txn,
            &retry_org,
            "https://iam.test",
            Selection {
                mode: Mode::Shared,
                intent: Uuid::new_v4(),
            },
        )
        .await?
        .map(|org| org.id);
        assert_eq!(recovered, Some(existing_id));
        txn.rollback().await?;
        Ok(())
    }
}
