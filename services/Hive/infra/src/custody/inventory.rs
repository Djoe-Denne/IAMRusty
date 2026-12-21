use super::{
    writer::{field, sql, storage, CustodyTxn},
    Current, ProtectedStore,
};
use hive_domain::port::custody::{Dependencies, Fault, Observation, Report, Snapshot};
use rustycog::permission::PrincipalRef;
use sea_orm::ConnectionTrait;

async fn dependencies(scope: &CustodyTxn, state: &Current) -> Result<Vec<Dependencies>, Fault> {
    let rows = scope
        .transaction()
        .query_all_raw(sql(
            "WITH versions AS (
           SELECT key_version, purpose='project' AND
                  revision < max(revision) OVER (PARTITION BY object_id,purpose) AS historical
           FROM hive_protected_records WHERE organization_id=$1
         ), totals AS (
           SELECT key_version, count(*) FILTER (WHERE NOT historical) AS live,
             count(*) FILTER (WHERE historical) AS historical FROM versions GROUP BY key_version
         ), copies AS (
           SELECT key_version,count(*) AS backups FROM hive_protected_copies
           WHERE organization_id=$1 GROUP BY key_version
         )
         SELECT key_version,coalesce(live,0) AS live,coalesce(historical,0) AS historical,
           coalesce(backups,0) AS backups FROM totals FULL JOIN copies USING(key_version)
         ORDER BY key_version",
            [scope.organization().into()],
        ))
        .await
        .map_err(storage)?;
    rows.into_iter()
        .map(|row| {
            let version = field(&row, "key_version")?;
            Ok(Dependencies {
                version,
                live: field(&row, "live")?,
                historical: field(&row, "historical")?,
                backups: field(&row, "backups")?,
                destroyed: version < state.policy.minimum_available,
            })
        })
        .collect()
}

async fn history(scope: &CustodyTxn) -> Result<Vec<Observation>, Fault> {
    let tx = scope.transaction();
    tx.query_all_raw(sql(
        "SELECT observed_at,operation,outcome,reference,key_version FROM hive_custody_audit
         WHERE organization_id=$1 ORDER BY sequence DESC LIMIT 32",
        [scope.organization().into()],
    ))
    .await
    .map_err(storage)?
    .iter()
    .map(|row| {
        Ok(Observation {
            at: field(row, "observed_at")?,
            operation: field(row, "operation")?,
            outcome: field(row, "outcome")?,
            reference: field(row, "reference")?,
            version: field(row, "key_version")?,
        })
    })
    .collect()
}

async fn snapshots(scope: &CustodyTxn, state: &Current) -> Result<Vec<Snapshot>, Fault> {
    let active = state.policy.active.as_ref().map_or(0, |key| key.version);
    let tx = scope.transaction();
    tx.query_all_raw(sql(
        "SELECT s.snapshot_id,s.created_at,s.verified_at,s.record_count,
           count(*) FILTER (WHERE c.key_version >= $2 AND c.key_version < $3) AS remaining,
           count(*) FILTER (WHERE c.key_version < $2) AS lost,
           count(c.record_id) AS copies
         FROM hive_protected_snapshots s LEFT JOIN hive_protected_copies c
           USING(organization_id,snapshot_id)
         WHERE s.organization_id=$1 GROUP BY s.organization_id,s.snapshot_id
         ORDER BY s.created_at DESC,s.snapshot_id",
        [
            scope.organization().into(),
            state.policy.minimum_available.into(),
            active.into(),
        ],
    ))
    .await
    .map_err(storage)?
    .into_iter()
    .map(|row| {
        let records = field::<i64>(&row, "record_count")?;
        if records.checked_add(1) != Some(field(&row, "copies")?) {
            return Err(Fault::Integrity);
        }
        let lost = field::<i64>(&row, "lost")?;
        Ok(Snapshot {
            id: field(&row, "snapshot_id")?,
            created_at: field(&row, "created_at")?,
            verified_at: if lost == 0 {
                field(&row, "verified_at")?
            } else {
                None
            },
            remaining: field(&row, "remaining")?,
            lost,
            records,
        })
    })
    .collect()
}

impl ProtectedStore {
    pub(super) async fn report(
        &self,
        state: &Current,
        actor: &PrincipalRef,
    ) -> Result<Report, Fault> {
        let scope = self.fence(state, Some(actor)).await?;
        let tx = scope.transaction();
        let organization = scope.organization();
        let status = tx
            .query_one_raw(sql(
                "SELECT verified_at,last_outcome FROM hive_custody WHERE organization_id=$1",
                [organization.into()],
            ))
            .await
            .map_err(storage)?
            .ok_or(Fault::Storage)?;
        let active = state.policy.active.as_ref();
        let verified_at = field(&status, "verified_at")?;
        let last_outcome = field(&status, "last_outcome")?;
        drop(status);
        let report = Report {
            organization,
            generation: state.generation,
            mode: state.policy.mode,
            phase: state.policy.phase,
            reference: active.map(|key| key.reference),
            version: active.map(|key| key.version),
            verified_at,
            last_outcome,
            dependencies: dependencies(&scope, state).await?,
            snapshots: snapshots(&scope, state).await?,
            history: history(&scope).await?,
        };
        scope.commit().await.map_err(storage)?;
        Ok(report)
    }
}
