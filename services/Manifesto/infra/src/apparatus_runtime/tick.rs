//! Scan des bindings dûs et application via le port P0.

use chrono::{DateTime, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement, TransactionTrait as _,
};
use uuid::Uuid;

use apparatus_contracts::{ApparatusId, ApparatusRuntime, BindRequest, BindingId, ReleaseDigest};

use std::sync::Arc;
use std::time::Duration;

use super::cas::{claim_binding, write_bind_failure, write_observed};
use super::cleanup::apply_cleanup_due;
use super::derived_operation_id;
use crate::apparatus_mapping::legacy_to_apparatus;

/// Échec d'un passage d'application.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeApplyError {
    /// Erreur SQL.
    #[error("apparatus apply db: {0}")]
    Db(#[from] DbErr),
    /// Erreur du port runtime.
    #[error("apparatus apply: {0}")]
    Runtime(String),
}

struct DueRow {
    component_id: Uuid,
    digest: Option<String>,
    desired_generation: i64,
    component_type: String,
}

/// Applique une fois les bindings dûs (claim, bind, CAS observed).
///
/// # Errors
///
/// Retourne [`RuntimeApplyError`] si SQL ou le port échoue.
pub async fn apply_due_once(
    db: &DatabaseConnection,
    runtime: &dyn ApparatusRuntime,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<(), RuntimeApplyError> {
    apply_due_once_inner(db, runtime, owner, now, true).await
}

/// Comme [`apply_due_once`] mais omet le CAS observed (reprise crash).
///
/// # Errors
///
/// Retourne [`RuntimeApplyError`] si SQL ou le port échoue.
pub async fn apply_due_once_skip_observe(
    db: &DatabaseConnection,
    runtime: &dyn ApparatusRuntime,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<(), RuntimeApplyError> {
    apply_due_once_inner(db, runtime, owner, now, false).await
}

/// Bindings dûs + jobs de démontage dûs.
///
/// # Errors
///
/// Retourne [`RuntimeApplyError`] si SQL ou le port échoue.
pub async fn run_once(
    db: &DatabaseConnection,
    runtime: &dyn ApparatusRuntime,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<(), RuntimeApplyError> {
    apply_due_once(db, runtime, owner, now).await?;
    apply_cleanup_due(db, runtime, now).await
}

async fn apply_due_once_inner(
    db: &DatabaseConnection,
    runtime: &dyn ApparatusRuntime,
    owner: &str,
    now: DateTime<Utc>,
    write_observe: bool,
) -> Result<(), RuntimeApplyError> {
    let due = select_due(db, now).await?;
    for row in due {
        if let Err(error) = apply_one(db, runtime, owner, now, &row, write_observe).await {
            tracing::warn!(
                %error,
                component_id = %row.component_id,
                "apparatus apply row failed"
            );
        }
    }
    Ok(())
}

async fn select_due(db: &DatabaseConnection, now: DateTime<Utc>) -> Result<Vec<DueRow>, DbErr> {
    let candidates = db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT component_id, digest, desired_generation \
             FROM apparatus_bindings \
             WHERE source = 'managed' \
               AND desired_generation > observed_generation \
               AND (next_retry_at IS NULL OR next_retry_at <= $1) \
               AND NOT (next_retry_at IS NULL AND last_error_code IS NOT NULL)",
            [now.into()],
        ))
        .await?;
    let mut due = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let component_id: Uuid = candidate.try_get("", "component_id")?;
        let digest: Option<String> = candidate.try_get("", "digest")?;
        let desired_generation: i64 = candidate.try_get("", "desired_generation")?;
        let txn = db.begin().await?;
        tenant_vault::set_rls_setting(&txn, "app.current_component_id", &component_id.to_string())
            .await
            .map_err(|_| DbErr::Custom("failed to install component RLS scope".to_owned()))?;
        let component = txn
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pc.component_type \
                 FROM project_components pc \
                 WHERE pc.id = $1 \
                   AND NOT EXISTS (SELECT 1 FROM apparatus_runtime_bindings r \
                       WHERE r.project_id = pc.project_id AND r.binding_id = pc.id)",
                [component_id.into()],
            ))
            .await?;
        txn.commit().await?;
        if let Some(component) = component {
            due.push(DueRow {
                component_id,
                digest,
                desired_generation,
                component_type: component.try_get("", "component_type")?,
            });
        }
    }
    Ok(due)
}

async fn apply_one(
    db: &DatabaseConnection,
    runtime: &dyn ApparatusRuntime,
    owner: &str,
    now: DateTime<Utc>,
    row: &DueRow,
    write_observe: bool,
) -> Result<(), RuntimeApplyError> {
    let Some(digest_text) = row.digest.as_deref() else {
        return Ok(());
    };
    let Some(epoch) = claim_binding(db, row.component_id, owner, now).await? else {
        return Ok(());
    };
    let request = bind_request(row, digest_text)?;
    if let Err(error) = runtime.bind(&request) {
        tracing::warn!(
            %error,
            component_id = %row.component_id,
            "apparatus bind failed"
        );
        let rows_affected = write_bind_failure(
            db,
            row.component_id,
            row.desired_generation,
            epoch,
            owner,
            now,
        )
        .await?;
        if rows_affected == 0 {
            tracing::warn!(
                component_id = %row.component_id,
                generation = row.desired_generation,
                epoch,
                "apparatus fencing refused bind-failure write"
            );
        }
        return Ok(());
    }
    if write_observe {
        let rows_affected = write_observed(
            db,
            row.component_id,
            row.desired_generation,
            digest_text,
            epoch,
            owner,
            now,
        )
        .await?;
        if rows_affected == 0 {
            tracing::warn!(
                component_id = %row.component_id,
                generation = row.desired_generation,
                epoch,
                "apparatus fencing refused observed write"
            );
        }
    }
    Ok(())
}

/// Boucle d'intervalle : `apply_due_once` à chaque tick.
pub async fn run_tick_loop(
    db: impl Into<Arc<DatabaseConnection>>,
    runtime: Arc<dyn ApparatusRuntime>,
    owner: String,
    tick_interval: Duration,
) {
    let db = db.into();
    let start = tokio::time::Instant::now() + tick_interval;
    let mut interval = tokio::time::interval_at(start, tick_interval);
    loop {
        interval.tick().await;
        let now = Utc::now();
        if let Err(error) = run_once(&db, runtime.as_ref(), &owner, now).await {
            tracing::warn!(%error, "apparatus tick failed");
        }
    }
}

fn bind_request(row: &DueRow, digest_text: &str) -> Result<BindRequest, RuntimeApplyError> {
    let apparatus = legacy_to_apparatus(&row.component_type).ok_or_else(|| {
        RuntimeApplyError::Runtime(format!("unmapped component type {}", row.component_type))
    })?;
    let generation = u64::try_from(row.desired_generation)
        .map_err(|_| RuntimeApplyError::Runtime("desired_generation is negative".to_owned()))?;
    Ok(BindRequest {
        binding_id: BindingId::new(&row.component_id.to_string())
            .map_err(|error| RuntimeApplyError::Runtime(error.to_string()))?,
        apparatus_id: ApparatusId::new(apparatus)
            .map_err(|error| RuntimeApplyError::Runtime(error.to_string()))?,
        release_digest: ReleaseDigest::new(digest_text)
            .map_err(|error| RuntimeApplyError::Runtime(error.to_string()))?,
        operation_id: derived_operation_id(row.component_id, generation, "bind"),
        config: None,
    })
}

#[cfg(test)]
mod scoped_rls_tests {
    use super::select_due;
    use crate::apparatus_runtime::cas::claim_binding;
    use chrono::Utc;
    use sea_orm::{DbBackend, MockDatabase};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[tokio::test]
    async fn select_due_and_claim_binding_install_component_rls_scope(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let comp = Uuid::new_v4();
        let comp_scope = vec![BTreeMap::from([(
            "rls_scope".to_owned(),
            sea_orm::Value::from(comp.to_string()),
        )])];
        let due_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([
                ("component_id".to_owned(), sea_orm::Value::from(comp)),
                (
                    "digest".to_owned(),
                    sea_orm::Value::from(Some("sha256:abc".to_owned())),
                ),
                ("desired_generation".to_owned(), sea_orm::Value::from(2_i64)),
            ])]])
            .append_query_results([comp_scope.clone()])
            .append_query_results([vec![BTreeMap::from([(
                "component_type".to_owned(),
                sea_orm::Value::from("taskboard".to_owned()),
            )])]])
            .into_connection();
        let due = select_due(&due_db, Utc::now()).await?;
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].component_id, comp);
        assert_eq!(due[0].component_type, "taskboard");

        let claim_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([comp_scope])
            .append_query_results([vec![BTreeMap::from([(
                "lease_epoch".to_owned(),
                sea_orm::Value::from(4_i64),
            )])]])
            .into_connection();
        assert_eq!(
            claim_binding(&claim_db, comp, "worker-1", Utc::now()).await?,
            Some(4)
        );
        Ok(())
    }
}
