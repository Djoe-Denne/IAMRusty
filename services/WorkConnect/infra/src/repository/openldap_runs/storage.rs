//! Only called while holding the existing publication organization/head lock.

use sqlx::{postgres::PgRow, PgConnection, Row};
use uuid::Uuid;
use work_connect_domain::provisioning::{Binding, DirectoryRevision, Head, Position, Reason};

use super::{
    super::claims::{counter, read_counter, unavailable},
    OpenLdapAttempt, RunOutcome, SealedExport,
};

// Reader deadline is 30 seconds; retain a bounded completion window.
const LEASE_SECONDS: i32 = 45;

pub(super) struct StoredRun {
    pub(super) base: Head,
    pub(super) token: Option<Uuid>,
    pub(super) lease_ms: u64,
    pub(super) outcome: Option<RunOutcome>,
}

pub(super) async fn find(
    db: &mut PgConnection,
    manifest: &SealedExport,
) -> Result<Option<StoredRun>, Reason> {
    let row = sqlx::query(
        "SELECT binding, projection, source_position, base_cursor, base_revision, base_needs_cut,
                attempt, COALESCE(GREATEST(0,
                    FLOOR(EXTRACT(EPOCH FROM (lease_until - clock_timestamp())) * 1000)::bigint),
                    0) AS lease_ms, outcome
           FROM work_connect_openldap_runs WHERE organization_id=$1 AND run=$2",
    )
    .bind(manifest.binding.scope.organization)
    .bind(manifest.export_id)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?;
    row.as_ref().map(|row| decode(row, manifest)).transpose()
}

fn decode(row: &PgRow, manifest: &SealedExport) -> Result<StoredRun, Reason> {
    let binding: &str = row.try_get("binding").map_err(unavailable)?;
    let binding: Binding = serde_json::from_str(binding).map_err(unavailable)?;
    let projection: &[u8] = row.try_get("projection").map_err(unavailable)?;
    if binding != manifest.binding
        || projection != manifest.projection.as_slice()
        || read_counter(row, "source_position")? != manifest.position.0
    {
        return Err(Reason::Conflict);
    }
    let outcome: Option<&str> = row.try_get("outcome").map_err(unavailable)?;
    let outcome = outcome
        .map(serde_json::from_str)
        .transpose()
        .map_err(unavailable)?;
    if matches!(
        outcome,
        Some(RunOutcome::Ready | RunOutcome::Reading | RunOutcome::Stale | RunOutcome::Superseded)
    ) {
        return Err(Reason::Unavailable);
    }
    Ok(StoredRun {
        base: Head {
            binding,
            cursor: Position(read_counter(row, "base_cursor")?),
            revision: DirectoryRevision(read_counter(row, "base_revision")?),
            needs_cut: row.try_get("base_needs_cut").map_err(unavailable)?,
        },
        token: row.try_get("attempt").map_err(unavailable)?,
        lease_ms: read_counter(row, "lease_ms")?,
        outcome,
    })
}

pub(super) async fn insert(
    db: &mut PgConnection,
    manifest: &SealedExport,
    base: Head,
) -> Result<(), Reason> {
    let binding = manifest.binding;
    let rows = sqlx::query(
        "INSERT INTO work_connect_openldap_runs
         (organization_id,population_id,epoch,run,binding,projection,source_position,
          base_cursor,base_revision,base_needs_cut)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(manifest.export_id)
    .bind(serde_json::to_string(&binding).map_err(unavailable)?)
    .bind(manifest.projection.as_slice())
    .bind(counter(manifest.position.0)?)
    .bind(counter(base.cursor.0)?)
    .bind(counter(base.revision.0)?)
    .bind(base.needs_cut)
    .execute(db)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if rows != 1 {
        return Err(Reason::Unavailable);
    }
    Ok(())
}

pub(super) async fn claim(db: &mut PgConnection, manifest: &SealedExport) -> Result<Uuid, Reason> {
    let token = Uuid::new_v4();
    let rows = sqlx::query(
        "UPDATE work_connect_openldap_runs SET attempt=$3, outcome=NULL,
                lease_until=clock_timestamp() + $4::integer * interval '1 second'
          WHERE organization_id=$1 AND run=$2 AND (attempt IS NULL OR lease_until <= clock_timestamp())
            AND NOT EXISTS (
              SELECT 1 FROM work_connect_openldap_runs active
              WHERE active.organization_id=$1 AND active.run<>$2
                AND active.attempt IS NOT NULL AND active.lease_until > clock_timestamp()
            )",
    )
    .bind(manifest.binding.scope.organization)
    .bind(manifest.export_id)
    .bind(token)
    .bind(LEASE_SECONDS)
    .execute(db)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if rows != 1 {
        return Err(Reason::Conflict);
    }
    Ok(token)
}

pub(super) async fn finish(
    db: &mut PgConnection,
    attempt: &OpenLdapAttempt,
    outcome: RunOutcome,
) -> Result<(), Reason> {
    let rows = sqlx::query(
        "UPDATE work_connect_openldap_runs SET outcome=$4, attempt=NULL, lease_until=NULL
         WHERE organization_id=$1 AND run=$2 AND attempt=$3 AND lease_until > clock_timestamp()",
    )
    .bind(attempt.manifest.binding.scope.organization)
    .bind(attempt.manifest.export_id)
    .bind(attempt.token)
    .bind(serde_json::to_string(&outcome).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?
    .rows_affected();
    if rows != 1 {
        return Err(Reason::Stale);
    }
    Ok(())
}
