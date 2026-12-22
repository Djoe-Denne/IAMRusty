#![cfg(feature = "writer")]

use authorization_journal::{
    writer, Audience, Cursor, Delta, Error, Grant, Head, Level, Phase, Position, Principal, Root,
    Writer,
};
use chrono::{DateTime, Utc};
use rustycog::{core::error::ServiceError, events::DomainEvent, outbox::OutboxRecorder};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, TransactionTrait};
use serial_test::serial;
use std::{collections::HashMap, sync::Arc};
use testcontainers::{runners::AsyncRunner, ImageExt};
use testcontainers_modules::postgres::Postgres;
use uuid::Uuid;

const OUTBOX_DDL: &str = r"
CREATE TABLE rustycog_outbox_events (
    id UUID PRIMARY KEY,
    event_id UUID NOT NULL UNIQUE,
    event_type TEXT NOT NULL,
    aggregate_id UUID NOT NULL,
    version INTEGER NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL,
    payload_json JSONB NOT NULL,
    metadata_json JSONB NOT NULL,
    status TEXT NOT NULL,
    attempts INTEGER NOT NULL,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    locked_by TEXT,
    locked_until TIMESTAMPTZ,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL
);
";

#[derive(Debug)]
struct SampleEvent {
    id: Uuid,
    aggregate: Uuid,
}

impl DomainEvent for SampleEvent {
    fn event_type(&self) -> &'static str {
        "member_removed"
    }

    fn event_id(&self) -> Uuid {
        self.id
    }

    fn aggregate_id(&self) -> Uuid {
        self.aggregate
    }

    fn occurred_at(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn version(&self) -> u32 {
        1
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        Ok(serde_json::json!({ "aggregate": self.aggregate }).to_string())
    }

    fn metadata(&self) -> HashMap<String, String> {
        HashMap::new()
    }
}

async fn boot_writer_db(
    writer_name: &str,
) -> (
    testcontainers::ContainerAsync<Postgres>,
    Arc<DatabaseConnection>,
) {
    let container = Postgres::default()
        .with_tag("15-alpine")
        .start()
        .await
        .expect("start Postgres testcontainer");
    let port = container.get_host_port_ipv4(5432).await.expect("pg port");
    let url = format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres");
    let db = Database::connect(&url).await.expect("connect Postgres");
    db.execute_unprepared(OUTBOX_DDL).await.expect("outbox ddl");
    db.execute_unprepared(include_str!("../schema.sql"))
        .await
        .expect("journal schema");
    db.execute_unprepared(&format!(
        "INSERT INTO authorization_stream (writer) VALUES ('{writer_name}');"
    ))
    .await
    .expect("seed stream");
    (container, Arc::new(db))
}

async fn commit_grant(db: &DatabaseConnection, org: Uuid, alice: &Principal, delta: Delta) {
    let txn = db.begin().await.unwrap();
    let evt = SampleEvent {
        id: Uuid::new_v4(),
        aggregate: org,
    };
    writer::record(
        &txn,
        &OutboxRecorder::new(),
        Root::Organization(org),
        Audience::Principal(alice.clone()),
        delta,
        &[&evt],
    )
    .await
    .unwrap();
    txn.commit().await.unwrap();
}

#[tokio::test]
#[serial]
async fn writer_records_versions_feed_and_contiguous_acknowledgments() {
    let (_pg, db) = boot_writer_db("hive").await;
    let feed = writer::feed(db.clone(), Writer::Hive);
    let proj = writer::projection(db.clone(), Writer::Hive);
    let start = feed.heartbeat().await.expect("initial cursor");
    assert_eq!(start.offset, 0);

    let org = Uuid::new_v4();
    let root = Root::Organization(org);
    let alice = Principal {
        issuer: "https://platform.example/iam".into(),
        subject: Uuid::new_v4(),
    };
    let grant = Grant::Organization {
        principal: alice.clone(),
        level: Level::Write,
    };
    commit_grant(
        &db,
        org,
        &alice,
        Delta {
            removed: vec![],
            added: vec![grant.clone()],
        },
    )
    .await;
    commit_grant(
        &db,
        org,
        &alice,
        Delta {
            removed: vec![grant],
            added: vec![],
        },
    )
    .await;

    let snap = writer::snapshot(&db).await.unwrap();
    let (stream_id, head) = writer::versions(&snap, root, &Audience::Principal(alice.clone()))
        .await
        .unwrap();
    assert_eq!(stream_id, start.stream);
    assert_eq!(
        head,
        Head {
            committed: 2,
            projected: 0
        }
    );
    assert_eq!(
        writer::versions(&snap, Root::Project(org), &Audience::Principal(alice)).await,
        Err(Error::Invalid)
    );
    snap.commit().await.unwrap();

    let pending = proj.pending(None).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].generation, 1);

    let entry1 = proj.entry(root, 1).await.unwrap();
    let entry2 = proj.entry(root, 2).await.unwrap();
    assert_eq!(proj.entry(root, 99).await, Err(Error::Gap));
    assert_eq!(proj.entry(root, 0).await, Err(Error::Invalid));
    assert_eq!(proj.entry(Root::Project(org), 1).await, Err(Error::Invalid));

    assert_eq!(proj.acknowledge(entry2.position).await, Err(Error::Gap));
    proj.acknowledge(entry1.position).await.unwrap();
    proj.acknowledge(entry1.position).await.unwrap();
    proj.acknowledge(entry2.position).await.unwrap();
    assert_eq!(proj.pending(None).await.unwrap(), Vec::new());

    let mut bad_pos = Position {
        stream: Uuid::new_v4(),
        ..entry1.position
    };
    assert_eq!(proj.acknowledge(bad_pos).await, Err(Error::Invalid));
    bad_pos.root = Root::Project(org);
    assert_eq!(proj.acknowledge(bad_pos).await, Err(Error::Invalid));

    let page = feed.replay(start).await.unwrap();
    assert_eq!(page.notices.len(), 4);
    assert_eq!(page.notices[0].phase, Phase::Committed);
    assert_eq!(page.notices[2].phase, Phase::Projected);
    assert_eq!(
        page.through,
        Cursor {
            stream: start.stream,
            offset: 4
        }
    );
}
