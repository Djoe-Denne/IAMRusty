//! Shared by the Hive and IAM Postgres targets only. Each test owns a fresh
//! transactional schema and runs the registered producer migrations in it.

use super::{
    delivery_migration::{MigrationTrait, Migrator, MigratorTrait},
    DELIVERY_STEPS,
};
use chrono::{DateTime, Utc};
use delivery_envelope::migration::with_fixture_key;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

struct Upgrade;

#[async_trait::async_trait]
impl MigratorTrait for Upgrade {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        // Exclude unrelated migrations, in particular IAM's public-schema
        // projections, from this isolated historical data set.
        let steps: Vec<_> = Migrator::migrations()
            .into_iter()
            .filter(|step| DELIVERY_STEPS.contains(&step.name()))
            .collect();
        let names: Vec<_> = steps.iter().map(|step| step.name()).collect();
        assert_eq!(names, DELIVERY_STEPS);
        steps
    }
}

pub async fn prepare(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    let schema = format!("delivery_upgrade_{}", Uuid::new_v4().simple());
    tx.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    let prior = u32::try_from(DELIVERY_STEPS.len() - 1).unwrap();
    Upgrade::up(tx, Some(prior)).await
}

pub struct Event {
    pub kind: &'static str,
    pub aggregate: Uuid,
    pub status: &'static str,
    pub occurred_at: DateTime<Utc>,
    pub fields: Value,
}

impl Event {
    fn row(self, index: usize) -> Value {
        // The input order is also the keyset order, including across page 128.
        let id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0000 + index as u128);
        let mut data = self.fields;
        data["event_id"] = json!(id);
        data["aggregate_id"] = json!(self.aggregate);
        data["event_type"] = json!(self.kind);
        data["version"] = json!(1);
        data["occurred_at"] = json!(self.occurred_at);
        data["metadata"] = json!({"source": "historical-producer"});
        let payload = if self.kind == "profile_email_verification_requested" {
            data
        } else {
            json!({"event_type": self.kind, "data": data})
        };
        json!({
            "event_id": id, "aggregate_id": self.aggregate, "event_type": self.kind,
            "occurred_at": self.occurred_at, "payload": payload, "status": self.status,
        })
    }
}

pub async fn seed(tx: &DatabaseTransaction, events: Vec<Event>) -> Result<(), DbErr> {
    let rows: Vec<_> = events
        .into_iter()
        .enumerate()
        .map(|(i, e)| e.row(i))
        .collect();
    let count = rows.len();
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO rustycog_outbox_events
               (id,event_id,aggregate_id,event_type,version,occurred_at,payload_json,
                metadata_json,status,attempts,next_attempt_at,created_at,updated_at)
             SELECT gen_random_uuid(), event_id, aggregate_id, event_type, 1, occurred_at,
                    payload, '{\"source\":\"historical-producer\"}'::jsonb, status,
                    CASE WHEN status='pending' THEN 0 ELSE 2 END,
                    occurred_at + interval '30 seconds', occurred_at, occurred_at
               FROM jsonb_to_recordset($1::jsonb) AS e(event_id uuid, aggregate_id uuid,
                    event_type text, occurred_at timestamptz, payload jsonb, status text)
              ORDER BY event_id DESC",
            [Value::Array(rows).into()],
        ))
        .await?;
    assert_eq!(inserted.rows_affected(), count as u64);
    Ok(())
}

pub async fn snapshot(tx: &DatabaseTransaction) -> Result<Vec<Value>, DbErr> {
    tx.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT to_jsonb(o) AS row FROM rustycog_outbox_events o ORDER BY event_id",
    ))
    .await?
    .iter()
    .map(|row| row.try_get("", "row"))
    .collect()
}

pub async fn upgrade(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    with_fixture_key(Upgrade::up(tx, Some(1))).await
}

pub async fn upgrade_twice(tx: &DatabaseTransaction) -> Result<Vec<Value>, DbErr> {
    let before = snapshot(tx).await?;
    assert!(before.len() > 128, "exercise the second keyset page");
    upgrade(tx).await?;
    let after = snapshot(tx).await?;
    Upgrade::down(tx, Some(1)).await?;
    upgrade(tx).await?;
    assert!(after == snapshot(tx).await?, "replay changed a sealed row");
    assert_eq!(before.len(), after.len());
    let mut payloads = Vec::with_capacity(after.len());
    for (mut old, mut new) in before.into_iter().zip(after) {
        assert_eq!(old["version"], 1);
        old["version"] = json!(2);
        let previous = old["payload_json"].take();
        let payload = new["payload_json"].take();
        assert!(old == new, "outbox identity or dispatch state changed");
        let data = payload.get("data").unwrap_or(&payload);
        let original = previous.get("data").unwrap_or(&previous);
        assert_eq!(previous.get("event_type"), payload.get("event_type"));
        assert_eq!(
            previous.get("data").is_some(),
            payload.get("data").is_some()
        );
        assert_eq!(data["version"], 2);
        for (field, value) in original.as_object().unwrap() {
            match field.as_str() {
                "version" => {}
                "verification_token" | "verification_url" | "reset_token" | "invitation_token" => {
                    assert!(data.get(field).is_none());
                    if let Some(proof) = value.as_str() {
                        assert!(!payload.to_string().contains(proof));
                    }
                }
                _ => assert!(data.get(field) == Some(value), "changed field {field}"),
            }
        }
        payloads.push(payload);
    }
    Ok(payloads)
}
