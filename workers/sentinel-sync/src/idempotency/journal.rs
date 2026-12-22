//! Durable per-root serialization. Only the worker's own database is locked
//! across projection. No call to a Hive or Manifesto writer holds this lock.
use super::PostgresEventLedger;
use crate::authorization::{schedule, CheckedWriter, JournalLedger, Schedule, Step};
use crate::translator::TupleDelta;
use anyhow::{ensure, Result};
use async_trait::async_trait;
use authorization_journal::{Binding, Position, Root, Writer};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement, TransactionTrait};
use std::sync::Arc;

pub(super) const SCHEMA: &str = r"
    CREATE TABLE IF NOT EXISTS sentinel_projection_roots (
        writer TEXT NOT NULL CHECK (writer IN ('hive','manifesto')),
        root_id UUID NOT NULL,
        stream_id UUID NOT NULL,
        binding JSONB NOT NULL,
        PRIMARY KEY (writer,root_id),
        UNIQUE (stream_id,root_id)
    );
    CREATE TABLE IF NOT EXISTS sentinel_projection_receipts (
        stream_id UUID NOT NULL,
        root_id UUID NOT NULL,
        generation BIGINT NOT NULL CHECK (generation>0),
        mutation_id UUID NOT NULL UNIQUE,
        removed BIGINT NOT NULL CHECK (removed>=0),
        added BIGINT NOT NULL CHECK (added>=0),
        completed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
        attempted_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
        acknowledged_at TIMESTAMPTZ,
        PRIMARY KEY (stream_id,root_id,generation),
        FOREIGN KEY (stream_id,root_id) REFERENCES sentinel_projection_roots(stream_id,root_id)
    );
    CREATE INDEX IF NOT EXISTS sentinel_projection_unsent
        ON sentinel_projection_receipts(attempted_at) WHERE acknowledged_at IS NULL;
";

const fn writer(position: Position) -> &'static str {
    match position.root.writer() {
        Writer::Hive => "hive",
        Writer::Manifesto => "manifesto",
    }
}

pub struct DurableProjection {
    ledger: Arc<PostgresEventLedger>,
    binding: serde_json::Value,
}

impl DurableProjection {
    /// # Errors
    /// Requires a stable store and authority for recoverable receipts.
    pub fn new(ledger: Arc<PostgresEventLedger>, binding: &Binding) -> Result<Self> {
        binding.validate()?;
        Ok(Self {
            ledger,
            binding: serde_json::to_value(binding)?,
        })
    }

    async fn lock(
        &self,
        txn: &DatabaseTransaction,
        position: Position,
    ) -> Result<Option<(i64, bool)>> {
        ensure!(position.valid(), "invalid projection position");
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO sentinel_projection_roots(writer,root_id,stream_id,binding)
             VALUES ($1,$2,$3,$4) ON CONFLICT (writer,root_id) DO NOTHING",
            [
                writer(position).into(),
                position.root.id().into(),
                position.stream.into(),
                self.binding.clone().into(),
            ],
        ))
        .await?;
        let locked = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM sentinel_projection_roots
                 WHERE writer=$1 AND root_id=$2 AND stream_id=$3 AND binding=$4 FOR UPDATE",
                [
                    writer(position).into(),
                    position.root.id().into(),
                    position.stream.into(),
                    self.binding.clone().into(),
                ],
            ))
            .await?;
        ensure!(locked.is_some(), "projection authority changed");
        // A separate statement observes the preceding lock holder's receipt.
        let last = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT generation,acknowledged_at IS NOT NULL AS sent
                 FROM sentinel_projection_receipts WHERE stream_id=$1 AND root_id=$2
                 ORDER BY generation DESC LIMIT 1",
                [position.stream.into(), position.root.id().into()],
            ))
            .await?;
        last.map(|row| Ok((row.try_get("", "generation")?, row.try_get("", "sent")?)))
            .transpose()
    }

    /// Rotate a bounded batch of unsent receipts, including responses lost
    /// after the writer's commit. Recovery never replays their tuple writes.
    ///
    /// # Errors
    /// Returns an error if durable receipts cannot be read or decoded.
    pub async fn outstanding(&self) -> Result<Vec<Position>> {
        let rows = self
            .ledger
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "WITH pending AS (
                    SELECT r.mutation_id,s.writer FROM sentinel_projection_receipts r
                    JOIN sentinel_projection_roots s USING(stream_id,root_id)
                    WHERE r.acknowledged_at IS NULL AND s.binding=$1
                    ORDER BY r.attempted_at LIMIT 32 FOR UPDATE OF r SKIP LOCKED
                 )
                 UPDATE sentinel_projection_receipts r SET attempted_at=clock_timestamp()
                 FROM pending p WHERE r.mutation_id=p.mutation_id
                 RETURNING p.writer,r.root_id,r.stream_id,r.mutation_id,r.generation",
                [self.binding.clone().into()],
            ))
            .await?;
        rows.into_iter()
            .map(|row| {
                let id = row.try_get("", "root_id")?;
                let root = match row.try_get::<String>("", "writer")?.as_str() {
                    "hive" => Root::Organization(id),
                    "manifesto" => Root::Project(id),
                    _ => anyhow::bail!("unknown projection authority"),
                };
                Ok(Position {
                    stream: row.try_get("", "stream_id")?,
                    root,
                    mutation: row.try_get("", "mutation_id")?,
                    generation: row.try_get("", "generation")?,
                })
            })
            .collect()
    }
}

fn identity(position: Position) -> [sea_orm::Value; 4] {
    [
        position.stream.into(),
        position.root.id().into(),
        position.generation.into(),
        position.mutation.into(),
    ]
}

#[async_trait]
impl JournalLedger for DurableProjection {
    async fn settle(
        &self,
        position: Position,
        delta: &TupleDelta,
        sink: &dyn CheckedWriter,
    ) -> Result<Step> {
        let txn = self.ledger.db.begin().await?;
        let last = self.lock(&txn, position).await?;
        let step = match schedule(last, position.generation)? {
            Schedule::Replay(n) => Step::Replay(n),
            Schedule::Duplicate => {
                let row = txn
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT 1 FROM sentinel_projection_receipts
                         WHERE stream_id=$1 AND root_id=$2 AND generation=$3 AND mutation_id=$4",
                        identity(position),
                    ))
                    .await?;
                ensure!(row.is_some(), "inconsistent projection history");
                Step::Acknowledge
            }
            Schedule::Apply => {
                sink.apply(delta).await?;
                let mut values = identity(position).to_vec();
                values.push(i64::try_from(delta.deletes.len())?.into());
                values.push(i64::try_from(delta.writes.len())?.into());
                txn.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO sentinel_projection_receipts
                     (stream_id,root_id,generation,mutation_id,removed,added)
                     VALUES ($1,$2,$3,$4,$5,$6)",
                    values,
                ))
                .await?;
                Step::Acknowledge
            }
        };
        txn.commit().await?;
        Ok(step)
    }

    async fn sent(&self, position: Position) -> Result<()> {
        let update = self
            .ledger
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE sentinel_projection_receipts
                 SET acknowledged_at=COALESCE(acknowledged_at,clock_timestamp())
                 WHERE stream_id=$1 AND root_id=$2 AND generation=$3 AND mutation_id=$4",
                identity(position),
            ))
            .await?;
        ensure!(update.rows_affected() == 1, "unknown projection receipt");
        Ok(())
    }
}
