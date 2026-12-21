//! Bounded version work and isolated restore checks. A snapshot contains a
//! separate authenticated manifest, including the immutable identity of every
//! payload. Rewrapping never changes that identity or overwrites live content.
use super::{
    envelope::{Binding, Record},
    transit::{Metadata, Transit},
    writer::{field, sql, storage, CustodyTxn},
    Current, ProtectedStore,
};
use hive_domain::{
    port::custody::{Fault, Purpose, Scope},
    service::custody_policy::Work,
};
use sea_orm::{ConnectionTrait, DbBackend, QueryResult, Statement};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const BATCH: usize = 4;
pub(super) const MAX_SNAPSHOT: usize = 64;

pub(super) struct Replacement {
    id: Uuid,
    previous: i32,
    wrapped: String,
}

pub(super) enum Change {
    None,
    Capture {
        snapshot: Uuid,
        count: i64,
        manifest: Box<Record>,
    },
    Check(Uuid),
    Advance {
        snapshot: Option<Uuid>,
        version: i32,
        replacements: Vec<Replacement>,
    },
}

fn manifest_digest(records: &[Record]) -> [u8; 32] {
    let mut digest = Sha256::new().chain_update(b"oodhive/custody/snapshot/v1");
    for record in records {
        digest.update(record.id.as_bytes());
        digest.update(&record.nonce);
        digest.update(Sha256::digest(&record.ciphertext));
    }
    digest.finalize().into()
}

// Check every row against the trusted scope before starting any provider
// work, including when a shared key is authorized for several organizations.
fn scoped_records(
    tx: &CustodyTxn,
    rows: &[QueryResult],
    snapshot: Option<Uuid>,
) -> Result<Vec<Record>, Fault> {
    rows.iter()
        .map(|row| {
            if let Some(expected) = snapshot {
                if field::<Uuid>(row, "snapshot_id")? != expected {
                    return Err(Fault::Integrity);
                }
            }
            Record::from_row(tx, row)
        })
        .collect()
}

async fn verify(records: &[Record], provider: &Transit, meta: &Metadata) -> Result<(), Fault> {
    for record in records {
        meta.require(record.version, false)?;
        // Verify each payload in operation-local memory. No plaintext is
        // exported to an operator or used to reinstate an old access policy.
        drop(record.open(provider).await?);
    }
    Ok(())
}

async fn replacements(
    records: &[Record],
    snapshot: Option<Uuid>,
    provider: &Transit,
    meta: &Metadata,
    version: i32,
) -> Result<Change, Fault> {
    meta.require(version, true)?;
    let mut replacements = Vec::new();
    for item in records {
        meta.require(item.version, false)?;
        let wrapped = item.rewrap(provider, version).await?;
        replacements.push(Replacement {
            id: item.id,
            previous: item.version,
            wrapped,
        });
    }
    Ok(Change::Advance {
        snapshot,
        version,
        replacements,
    })
}

impl ProtectedStore {
    async fn capture(
        &self,
        state: &Current,
        snapshot: Uuid,
        key: &Binding,
        provider: &Transit,
        meta: &Metadata,
    ) -> Result<Change, Fault> {
        let tx = state.scoped(&self.db).await?;
        let org = tx.organization();
        let rows = tx
            .transaction()
            .query_all_raw(sql(
                "SELECT * FROM hive_protected_records
                 WHERE organization_id=$1 ORDER BY record_id LIMIT 65",
                [org.into()],
            ))
            .await
            .map_err(storage)?;
        if !(1..=MAX_SNAPSHOT).contains(&rows.len()) {
            return Err(Fault::Limit);
        }
        let records = scoped_records(&tx, &rows, None)?;
        tx.commit().await.map_err(storage)?;
        drop(rows);
        verify(&records, provider, meta).await?;
        meta.require(key.version, true)?;
        let scope = Scope {
            organization: org,
            object: snapshot,
            purpose: Purpose::BackupManifest,
            revision: 0,
        };
        let manifest = Record::seal(scope, &manifest_digest(&records), provider, key).await?;
        Ok(Change::Capture {
            snapshot,
            count: i64::try_from(records.len()).map_err(storage)?,
            manifest: Box::new(manifest),
        })
    }

    async fn restore(
        &self,
        state: &Current,
        snapshot: Uuid,
        provider: &Transit,
        meta: &Metadata,
    ) -> Result<(), Fault> {
        let tx = state.scoped(&self.db).await?;
        let rows = tx
            .transaction()
            .query_all_raw(sql(
                "SELECT r.*,s.record_count FROM hive_protected_copies r
             JOIN hive_protected_snapshots s USING(organization_id,snapshot_id)
             WHERE r.organization_id=$1 AND r.snapshot_id=$2 ORDER BY r.record_id LIMIT 66",
                [tx.organization().into(), snapshot.into()],
            ))
            .await
            .map_err(storage)?;
        let count: i64 = field(rows.first().ok_or(Fault::Conflict)?, "record_count")?;
        if rows.len() > MAX_SNAPSHOT + 1 || usize::try_from(count).ok() != rows.len().checked_sub(1)
        {
            return Err(Fault::Integrity);
        }
        let mut records = scoped_records(&tx, &rows, Some(snapshot))?;
        tx.commit().await.map_err(storage)?;
        drop(rows);
        let position = records
            .iter()
            .position(|r| r.scope.purpose == Purpose::BackupManifest)
            .ok_or(Fault::Integrity)?;
        let manifest = records.remove(position);
        if manifest.scope.object != snapshot
            || manifest.scope.revision != 0
            || records
                .iter()
                .any(|r| r.scope.purpose == Purpose::BackupManifest)
        {
            return Err(Fault::Integrity);
        }
        meta.require(manifest.version, false)?;
        let expected = manifest.open(provider).await?;
        if expected.as_slice() != manifest_digest(&records) {
            return Err(Fault::Integrity);
        }
        drop(expected);
        verify(&records, provider, meta).await
    }

    // Rotation authenticates only the selected envelopes. It never certifies
    // restoration: a full manifest and payload check remains a separate action.
    async fn rotation_batch(
        &self,
        state: &Current,
        snapshot: Option<Uuid>,
    ) -> Result<Vec<Record>, Fault> {
        let versions = state.key_policy().rotation_window()?;
        let tx = state.scoped(&self.db).await?;
        let org = tx.organization();
        let params = [
            org.into(),
            versions.start.into(),
            versions.end.into(),
            i64::try_from(BATCH).map_err(storage)?.into(),
        ];
        let statement = if let Some(id) = snapshot {
            let summary = tx
                .transaction()
                .query_one_raw(sql(
                    "SELECT s.record_count, count(c.record_id) AS copies,
                        count(*) FILTER (WHERE c.purpose='backup_manifest' AND c.object_id=$2
                                         AND c.revision=0) AS manifests
                 FROM hive_protected_snapshots s
                 LEFT JOIN hive_protected_copies c USING (organization_id, snapshot_id)
                 WHERE s.organization_id=$1 AND s.snapshot_id=$2 GROUP BY s.record_count",
                    [org.into(), id.into()],
                ))
                .await
                .map_err(storage)?
                .ok_or(Fault::Conflict)?;
            let expected: i64 = field(&summary, "record_count")?;
            if !(1..=64).contains(&expected)
                || field::<i64>(&summary, "copies")? != expected + 1
                || field::<i64>(&summary, "manifests")? != 1
            {
                return Err(Fault::Integrity);
            }
            Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT * FROM hive_protected_copies WHERE organization_id=$1 AND snapshot_id=$5
                   AND key_version >= $2 AND key_version < $3 ORDER BY key_version,record_id LIMIT $4",
                params.into_iter().chain([id.into()]))
        } else {
            sql("SELECT * FROM hive_protected_records WHERE organization_id=$1
                   AND key_version >= $2 AND key_version < $3 ORDER BY key_version,record_id LIMIT $4",
                params)
        };
        let rows = tx
            .transaction()
            .query_all_raw(statement)
            .await
            .map_err(storage)?;
        let records = scoped_records(&tx, &rows, snapshot)?;
        tx.commit().await.map_err(storage)?;
        Ok(records)
    }

    pub(super) async fn maintenance(
        &self,
        state: &Current,
        work: Work,
        provider: &Transit,
        meta: &Metadata,
    ) -> Result<Change, Fault> {
        let key = state.active()?;
        match work {
            Work::Rewrap { snapshot } => {
                let records = self.rotation_batch(state, snapshot).await?;
                replacements(&records, snapshot, provider, meta, key.version).await
            }
            Work::Capture(snapshot) => self.capture(state, snapshot, key, provider, meta).await,
            Work::Check(snapshot) => {
                self.restore(state, snapshot, provider, meta).await?;
                Ok(Change::Check(snapshot))
            }
            _ => Err(Fault::Conflict),
        }
    }
}

async fn capture(
    scope: &CustodyTxn,
    snapshot: Uuid,
    count: i64,
    manifest: Record,
) -> Result<(), Fault> {
    let org = scope.organization();
    manifest.require_identity(
        Scope {
            organization: org,
            object: snapshot,
            purpose: Purpose::BackupManifest,
            revision: 0,
        },
        manifest.id,
    )?;
    let tx = scope.transaction();
    let saved = tx.execute_raw(sql(
        "INSERT INTO hive_protected_snapshots (organization_id,snapshot_id,record_count)
         SELECT $1,$2,$3 WHERE (SELECT count(*) FROM hive_protected_snapshots WHERE organization_id=$1)<32
         ON CONFLICT DO NOTHING", [org.into(),snapshot.into(),count.into()],
    )).await.map_err(storage)?;
    if saved.rows_affected() != 1 {
        return Err(Fault::Conflict);
    }
    let copies = tx.execute_raw(sql(
        "INSERT INTO hive_protected_copies SELECT r.*,$2 FROM hive_protected_records r WHERE r.organization_id=$1",
        [org.into(),snapshot.into()],
    )).await.map_err(storage)?;
    // Records are immutable and append-only. A concurrent insert invalidates
    // the prepared manifest, so the entire snapshot transaction rolls back.
    if copies.rows_affected() != u64::try_from(count).map_err(storage)? {
        return Err(Fault::Conflict);
    }
    tx.execute_raw(sql(
        "INSERT INTO hive_protected_copies
         (organization_id,record_id,object_id,purpose,revision,reference,key_version,wrapped,nonce,ciphertext,snapshot_id)
         VALUES ($1,$2,$3,'backup_manifest',0,$4,$5,$6,$7,$8,$3)",
        [org.into(),manifest.id.into(),snapshot.into(),manifest.reference.into(),manifest.version.into(),
         manifest.wrapped.into(),manifest.nonce.into(),manifest.ciphertext.into()],
    )).await.map_err(storage)?;
    Ok(())
}

impl Change {
    pub async fn commit(self, scope: &CustodyTxn, org: Uuid) -> Result<(), Fault> {
        if scope.organization() != org {
            return Err(Fault::Denied);
        }
        let tx = scope.transaction();
        match self {
            Self::None => (),
            Self::Capture {
                snapshot,
                count,
                manifest,
            } => capture(scope, snapshot, count, *manifest).await?,
            Self::Check(snapshot) => mark(scope, snapshot, true).await?,
            Self::Advance {
                snapshot,
                version,
                replacements,
            } => {
                if let Some(id) = snapshot.filter(|_| !replacements.is_empty()) {
                    mark(scope, id, false).await?;
                }
                for replacement in replacements {
                    let params = [
                        org.into(),
                        replacement.id.into(),
                        replacement.previous.into(),
                        version.into(),
                        replacement.wrapped.into(),
                    ];
                    let query = if let Some(id) = snapshot {
                        Statement::from_sql_and_values(DbBackend::Postgres,
                            "UPDATE hive_protected_copies SET key_version=$4,wrapped=$5
                             WHERE organization_id=$1 AND record_id=$2 AND key_version=$3 AND snapshot_id=$6",
                            params.into_iter().chain([id.into()]))
                    } else {
                        sql(
                            "UPDATE hive_protected_records SET key_version=$4,wrapped=$5
                             WHERE organization_id=$1 AND record_id=$2 AND key_version=$3",
                            params,
                        )
                    };
                    if tx
                        .execute_raw(query)
                        .await
                        .map_err(storage)?
                        .rows_affected()
                        != 1
                    {
                        return Err(Fault::Conflict);
                    }
                }
            }
        }
        Ok(())
    }
}

async fn mark(scope: &CustodyTxn, snapshot: Uuid, verified: bool) -> Result<(), Fault> {
    let org = scope.organization();
    let tx = scope.transaction();
    let changed = tx.execute_raw(sql(
        "UPDATE hive_protected_snapshots SET verified_at=CASE WHEN $3 THEN clock_timestamp() ELSE NULL END
         WHERE organization_id=$1 AND snapshot_id=$2",
         [org.into(),snapshot.into(),verified.into()],
    )).await.map_err(storage)?;
    if changed.rows_affected() != 1 {
        return Err(Fault::Conflict);
    }
    Ok(())
}
