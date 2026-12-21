//! PostgreSQL adapter used inside each owning service. Every business mutation
//! takes its aggregate lock first, then its head, and finally the stream row.
use crate::{
    Advance, Audience, Cursor, Delta, Entry, Error, Feed, Head, JournalEvent, Notice, Page, Phase,
    Position, Projection, Root, Writer, PAGE_SIZE,
};
use async_trait::async_trait;
use rustycog::{core::error::ServiceError, events::DomainEvent, outbox::OutboxRecorder};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait,
};
use std::sync::Arc;
use uuid::Uuid;

fn unavailable<T>(_: T) -> Error {
    Error::Unavailable
}

fn service(error: Error) -> ServiceError {
    ServiceError::infrastructure(error.to_string())
}

const fn name(writer: Writer) -> &'static str {
    match writer {
        Writer::Hive => "hive",
        Writer::Manifesto => "manifesto",
    }
}

async fn cursor(db: &impl ConnectionTrait, writer: Writer) -> Result<Cursor, Error> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT stream_id, last_cursor FROM authorization_stream WHERE singleton AND writer=$1",
            [name(writer).into()],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::Invalid)?;
    Ok(Cursor {
        stream: row.try_get("", "stream_id").map_err(unavailable)?,
        offset: row.try_get("", "last_cursor").map_err(unavailable)?,
    })
}

/// This connection must be the service's writer, including for cold reads.
///
/// # Errors
/// Refuses to return a transaction without a consistent, read-only snapshot.
pub async fn snapshot(db: &DatabaseConnection) -> Result<DatabaseTransaction, Error> {
    let txn = db.begin().await.map_err(unavailable)?;
    txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await
        .map_err(unavailable)?;
    Ok(txn)
}

async fn append_notice(
    txn: &DatabaseTransaction,
    position: Position,
    projected: bool,
) -> Result<(), Error> {
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "WITH next_cursor AS (
                UPDATE authorization_stream SET last_cursor=last_cursor+1
                WHERE singleton AND writer=$1 AND stream_id=$2 RETURNING last_cursor
             )
             INSERT INTO authorization_feed(cursor_id,root_id,generation,projected)
             SELECT last_cursor,$3,$4,$5 FROM next_cursor",
            [
                name(position.root.writer()).into(),
                position.stream.into(),
                position.root.id().into(),
                position.generation.into(),
                projected.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    if result.rows_affected() != 1 {
        return Err(Error::Invalid);
    }
    Ok(())
}

async fn next_position(txn: &DatabaseTransaction, root: Root) -> Result<Position, Error> {
    let stream = cursor(txn, root.writer()).await?.stream;
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO authorization_heads(root_id,committed) VALUES ($1,1)
             ON CONFLICT(root_id) DO UPDATE SET committed=authorization_heads.committed+1
             RETURNING committed",
            [root.id().into()],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::Unavailable)?;
    Ok(Position {
        stream,
        root,
        generation: row.try_get("", "committed").map_err(unavailable)?,
        mutation: Uuid::new_v4(),
    })
}

/// Record one complete mutation, including the original domain events. The
/// caller owns commit/rollback. There is no network delivery in this path.
///
/// # Errors
/// Any failure must abort the business transaction, including an outbox
/// serialization failure after the journal insert.
pub async fn record(
    txn: &DatabaseTransaction,
    outbox: &OutboxRecorder,
    root: Root,
    audience: Audience,
    delta: Delta,
    events: &[&dyn DomainEvent],
) -> Result<(), ServiceError> {
    let position = next_position(txn, root).await.map_err(service)?;
    let entry = Entry {
        position,
        audience,
        delta,
        events: events.iter().map(|event| event.event_id()).collect(),
    };
    entry.validate().map_err(service)?;
    let payload = serde_json::to_value(&entry).map_err(|_| service(Error::Invalid))?;
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO authorization_journal(root_id,generation,mutation_id,audience,payload)
         VALUES ($1,$2,$3,$4,$5)",
        [
            root.id().into(),
            position.generation.into(),
            position.mutation.into(),
            payload["audience"].clone().into(),
            payload.into(),
        ],
    ))
    .await
    .map_err(|_| service(Error::Unavailable))?;
    for event in events {
        let tagged = JournalEvent::new(*event, position).map_err(service)?;
        outbox.record(txn, &tagged).await?;
        if event.aggregate_id() != root.id() {
            return Err(service(Error::Invalid));
        }
    }
    append_notice(txn, position, false).await.map_err(service)
}

/// Read both positions for exactly one audience from the same snapshot as
/// the permission facts. The counter can skip unrelated audiences.
///
/// # Errors
/// Returns an error if the writer or scope cannot be established.
pub async fn versions(
    txn: &DatabaseTransaction,
    root: Root,
    audience: &Audience,
) -> Result<(Uuid, Head), Error> {
    if !audience.valid_for(root) || root.id().is_nil() {
        return Err(Error::Invalid);
    }
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT s.stream_id,
                COALESCE((SELECT generation FROM authorization_journal
                    WHERE root_id=$1 AND audience=$2 ORDER BY generation DESC LIMIT 1),0) AS committed,
                COALESCE((SELECT generation FROM authorization_journal
                    WHERE root_id=$1 AND audience=$2 AND generation<=h.projected
                    ORDER BY generation DESC LIMIT 1),0) AS projected
             FROM authorization_stream s LEFT JOIN authorization_heads h ON h.root_id=$1
             WHERE s.singleton AND s.writer=$3",
            [
                root.id().into(),
                serde_json::to_value(audience).map_err(unavailable)?.into(),
                name(root.writer()).into(),
            ],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::Invalid)?;
    Ok((
        row.try_get("", "stream_id").map_err(unavailable)?,
        read_head(&row)?,
    ))
}

fn read_head(row: &QueryResult) -> Result<Head, Error> {
    Ok(Head {
        committed: row.try_get("", "committed").map_err(unavailable)?,
        projected: row.try_get("", "projected").map_err(unavailable)?,
    })
}

struct Reader {
    db: Arc<DatabaseConnection>,
    writer: Writer,
}

/// Give cache subscribers only the read-only, scoped replay capability.
#[must_use]
pub fn feed(db: Arc<DatabaseConnection>, writer: Writer) -> Arc<dyn Feed> {
    Arc::new(Reader { db, writer })
}

/// Give only the authenticated Sentinel adapter the acknowledgment capability.
#[must_use]
pub fn projection(db: Arc<DatabaseConnection>, writer: Writer) -> Arc<dyn Projection> {
    Arc::new(Reader { db, writer })
}

fn notice(row: &QueryResult) -> Result<Notice, Error> {
    Ok(Notice {
        cursor: row.try_get("", "cursor_id").map_err(unavailable)?,
        position: serde_json::from_value(row.try_get("", "position").map_err(unavailable)?)
            .map_err(|_| Error::Invalid)?,
        audience: serde_json::from_value(row.try_get("", "audience").map_err(unavailable)?)
            .map_err(|_| Error::Invalid)?,
        phase: if row.try_get("", "projected").map_err(unavailable)? {
            Phase::Projected
        } else {
            Phase::Committed
        },
    })
}

#[async_trait]
impl Feed for Reader {
    async fn heartbeat(&self) -> Result<Cursor, Error> {
        cursor(self.db.as_ref(), self.writer).await
    }

    async fn replay(&self, after: Cursor) -> Result<Page, Error> {
        let txn = snapshot(&self.db).await?;
        let through = cursor(&txn, self.writer).await?;
        let limit = i64::try_from(PAGE_SIZE).map_err(unavailable)?;
        let rows = txn
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT f.cursor_id,f.projected,j.payload->'position' AS position,j.audience
                 FROM authorization_feed f JOIN authorization_journal j USING(root_id,generation)
                 WHERE f.cursor_id>$1 ORDER BY f.cursor_id LIMIT $2",
                [after.offset.into(), limit.into()],
            ))
            .await
            .map_err(unavailable)?;
        txn.commit().await.map_err(unavailable)?;
        let page = Page {
            through,
            notices: rows.iter().map(notice).collect::<Result<_, _>>()?,
        };
        page.validate(self.writer, after)?;
        Ok(page)
    }
}

#[async_trait]
impl Projection for Reader {
    async fn pending(&self, after: Option<Uuid>) -> Result<Vec<Position>, Error> {
        let rows = self.db.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT j.payload->'position' AS position,s.stream_id,j.root_id,j.generation,j.mutation_id
             FROM authorization_heads h JOIN authorization_journal j
               ON h.root_id=j.root_id AND j.generation=h.projected+1
             CROSS JOIN authorization_stream s WHERE s.writer=$1
               AND h.committed>h.projected AND ($2::uuid IS NULL OR h.root_id>$2)
             ORDER BY h.root_id LIMIT $3",
            [
                name(self.writer).into(),
                after.into(),
                i64::try_from(PAGE_SIZE).map_err(unavailable)?.into(),
            ],
        )).await.map_err(unavailable)?;
        rows.iter()
            .map(|row| {
                let position: Position =
                    serde_json::from_value(row.try_get("", "position").map_err(unavailable)?)
                        .map_err(|_| Error::Invalid)?;
                if !position.valid()
                    || position.root.writer() != self.writer
                    || position.stream
                        != row.try_get::<Uuid>("", "stream_id").map_err(unavailable)?
                    || position.root.id()
                        != row.try_get::<Uuid>("", "root_id").map_err(unavailable)?
                    || position.generation
                        != row.try_get::<i64>("", "generation").map_err(unavailable)?
                    || position.mutation
                        != row
                            .try_get::<Uuid>("", "mutation_id")
                            .map_err(unavailable)?
                {
                    return Err(Error::Invalid);
                }
                Ok(position)
            })
            .collect()
    }

    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error> {
        if root.writer() != self.writer || generation <= 0 {
            return Err(Error::Invalid);
        }
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT j.payload,j.mutation_id,s.stream_id
                 FROM authorization_journal j CROSS JOIN authorization_stream s
                 WHERE j.root_id=$1 AND j.generation=$2 AND s.writer=$3",
                [
                    root.id().into(),
                    generation.into(),
                    name(self.writer).into(),
                ],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(Error::Gap)?;
        let entry: Entry = serde_json::from_value(row.try_get("", "payload").map_err(unavailable)?)
            .map_err(|_| Error::Invalid)?;
        entry.validate()?;
        let expected = Position {
            stream: row.try_get("", "stream_id").map_err(unavailable)?,
            root,
            generation,
            mutation: row.try_get("", "mutation_id").map_err(unavailable)?,
        };
        if entry.position != expected {
            return Err(Error::Invalid);
        }
        Ok(entry)
    }

    async fn acknowledge(&self, position: Position) -> Result<(), Error> {
        if !position.valid() || position.root.writer() != self.writer {
            return Err(Error::Invalid);
        }
        let txn = self.db.begin().await.map_err(unavailable)?;
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT h.committed,h.projected FROM authorization_heads h
                 JOIN authorization_journal j USING(root_id) CROSS JOIN authorization_stream s
                 WHERE j.root_id=$1 AND j.generation=$2 AND j.mutation_id=$3
                     AND s.writer=$4 AND s.stream_id=$5 FOR UPDATE OF h",
                [
                    position.root.id().into(),
                    position.generation.into(),
                    position.mutation.into(),
                    name(self.writer).into(),
                    position.stream.into(),
                ],
            ))
            .await
            .map_err(unavailable)?
            .ok_or(Error::Invalid)?;
        if read_head(&row)?.advance(position.generation)? == Advance::Next {
            let result = txn
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE authorization_heads SET projected=$2
                     WHERE root_id=$1 AND projected=$2::bigint-1 AND committed>=$2",
                    [position.root.id().into(), position.generation.into()],
                ))
                .await
                .map_err(unavailable)?;
            if result.rows_affected() != 1 {
                return Err(Error::Gap);
            }
            append_notice(&txn, position, true).await?;
        }
        txn.commit().await.map_err(unavailable)
    }
}
