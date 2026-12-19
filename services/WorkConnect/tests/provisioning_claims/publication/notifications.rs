use anyhow::{anyhow, ensure, Result};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;
use work_connect_domain::{
    port::repository::ProvisioningRepository,
    provisioning::{Admin, Authority, Binding, Input, Reason, Report},
};
use work_connect_infra::repository::{RevisionClaim, Store};

const KIND: &str = "work_connect.directory_revision_published";

pub(super) async fn check_first_event(pool: &PgPool, binding: Binding) -> Result<()> {
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT
          (SELECT count(*) FROM work_connect_publication_intents WHERE organization_id=$1 AND population_id=$2),
          (SELECT count(*) FROM rustycog_outbox_events WHERE event_type=$3 AND aggregate_id=$2
             AND payload_json->>'organization_id'=$1::uuid::text)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(KIND)
    .fetch_one(pool)
    .await?;
    ensure!(counts == (1, 1));
    Ok(())
}

pub(super) async fn check_insert_rollback(
    store: &Store,
    observer: &PgPool,
    actor: Authority,
    input: &Input,
    operation: Uuid,
) -> Result<()> {
    sqlx::query(
        "ALTER TABLE rustycog_outbox_events ADD CONSTRAINT fixture_reject_notification
         CHECK (payload_json->>'directory_revision' <> '5')",
    )
    .execute(observer)
    .await?;
    ensure!(store.apply(actor, input).await == Err(Reason::Unavailable));
    no_publication(observer, operation).await?;
    sqlx::query("ALTER TABLE rustycog_outbox_events DROP CONSTRAINT fixture_reject_notification")
        .execute(observer)
        .await?;

    // Fail at commit, after both the journal and the notification insert succeeded.
    sqlx::raw_sql(
        "CREATE FUNCTION fixture_reject_writer_commit() RETURNS trigger AS $$
             BEGIN RAISE EXCEPTION 'fixture deferred publication failure'; END;
         $$ LANGUAGE plpgsql;
         CREATE CONSTRAINT TRIGGER fixture_reject_writer_commit
             AFTER UPDATE ON work_connect_provisioning_heads DEFERRABLE INITIALLY DEFERRED
             FOR EACH ROW WHEN (NEW.directory_revision = 5)
             EXECUTE FUNCTION fixture_reject_writer_commit()",
    )
    .execute(observer)
    .await?;
    ensure!(store.apply(actor, input).await == Err(Reason::Unavailable));
    no_publication(observer, operation).await?;
    sqlx::raw_sql(
        "DROP TRIGGER fixture_reject_writer_commit ON work_connect_provisioning_heads;
         DROP FUNCTION fixture_reject_writer_commit()",
    )
    .execute(observer)
    .await?;
    Ok(())
}

async fn no_publication(observer: &PgPool, operation: Uuid) -> Result<()> {
    super::check_state(observer, 3, 4, false).await?;
    let state: (i64, i64, bool, bool, i64) = sqlx::query_as(
        "SELECT
            (SELECT revision FROM work_connect_directory),
            (SELECT count(*) FROM work_connect_snapshot_reviews WHERE source_position=4),
            EXISTS(SELECT 1 FROM work_connect_receipts WHERE source_position=4),
            EXISTS(SELECT 1 FROM work_connect_controls WHERE control_id=$1),
            (SELECT count(*) FROM rustycog_outbox_events WHERE event_type=$2)",
    )
    .bind(operation)
    .bind(KIND)
    .fetch_one(observer)
    .await?;
    ensure!(state == (4, 1, false, false, 4));
    Ok(())
}

pub(super) async fn pending_revision(
    pool: &PgPool,
    binding: Binding,
    report: Report,
) -> Result<Uuid> {
    let events: Vec<(Uuid, Uuid, i32, String, String, String, i32)> = sqlx::query_as(
        "SELECT event_id, aggregate_id, version, payload_json::text, metadata_json::text,
                status, attempts FROM rustycog_outbox_events
          WHERE event_type=$1 AND payload_json->>'directory_revision'=$2
            AND payload_json->>'organization_id'=$3::uuid::text AND aggregate_id=$4
            AND payload_json->>'binding_epoch'=$5",
    )
    .bind(KIND)
    .bind(report.revision.0.to_string())
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(binding.epoch.0.to_string())
    .fetch_all(pool)
    .await?;
    let [(event_id, aggregate, version, payload, metadata, status, attempts)] = events.as_slice()
    else {
        return Err(anyhow!("expected one notification for confirmed revision"));
    };
    ensure!(!event_id.is_nil() && *aggregate == binding.scope.population && *version == 1);
    ensure!(status == "pending" && *attempts == 0);
    ensure!(serde_json::from_str::<Value>(metadata)? == json!({}));
    ensure!(
        serde_json::from_str::<Value>(payload)?
            == json!({
                "organization_id": binding.scope.organization,
                "population_id": binding.scope.population,
                "binding_epoch": binding.epoch.0,
                "directory_revision": report.revision.0,
                "counts": {
                    "people": report.counts.people,
                    "groups": report.counts.groups,
                    "edges": report.counts.edges,
                    "withdrawals": report.counts.withdrawals,
                },
            })
    );
    Ok(*event_id)
}

pub(super) async fn check_dispatch(
    first: &Store,
    peer: &Store,
    observer: &PgPool,
    id: Uuid,
) -> Result<()> {
    // Keep only the examined event due. The other rows are retained.
    sqlx::query(
        "UPDATE rustycog_outbox_events SET next_attempt_at='infinity'
         WHERE event_type=$1 AND event_id<>$2",
    )
    .bind(KIND)
    .bind(id)
    .execute(observer)
    .await?;
    check_invalid_notification(first, observer).await?;
    let decoys = seed_other_events(observer, id).await?;
    let mut barrier = observer.begin().await?;
    let locked: Uuid = sqlx::query_scalar(
        "SELECT event_id FROM rustycog_outbox_events WHERE event_id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *barrier)
    .await?;
    ensure!(locked == id);
    let skipped = tokio::time::timeout(Duration::from_secs(3), first.claim_revision_notification())
        .await?
        .map_err(|_| anyhow!("claim failed while skipping a row lock"))?;
    ensure!(skipped.is_none());
    barrier.rollback().await?;
    let untouched: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM rustycog_outbox_events
         WHERE event_id IN ($1,$2) AND status='pending' AND attempts=0",
    )
    .bind(decoys[0])
    .bind(decoys[1])
    .fetch_one(observer)
    .await?;
    ensure!(untouched == 2);

    let (a, b) = tokio::join!(
        first.claim_revision_notification(),
        peer.claim_revision_notification()
    );
    let ((Ok(Some(original)), Ok(None)) | (Ok(None), Ok(Some(original)))) = (a, b) else {
        return Err(anyhow!("expected exactly one claim across writer pools"));
    };
    ensure!(original.event().event_id() == id);
    sqlx::query(
        "UPDATE rustycog_outbox_events SET locked_until = clock_timestamp() - interval '1 second',
             next_attempt_at = clock_timestamp() - interval '1 second'
         WHERE event_id=$1",
    )
    .bind(id)
    .execute(observer)
    .await?;
    ensure!(first.acknowledge_revision_notification(&original).await == Ok(false));
    let replacement = claim(peer).await?;
    same_event(&original, &replacement)?;
    ensure!(first.acknowledge_revision_notification(&original).await == Ok(false));
    ensure!(first.fail_revision_notification(&original).await == Ok(false));
    ensure!(peer.fail_revision_notification(&replacement).await == Ok(true));
    check_retry_and_ack(first, observer, &replacement).await
}

async fn check_invalid_notification(store: &Store, pool: &PgPool) -> Result<()> {
    let id = Uuid::new_v4();
    let population = Uuid::new_v4();
    let insert = "INSERT INTO rustycog_outbox_events
        (id, event_id, event_type, aggregate_id, version, occurred_at,
         payload_json, metadata_json, status, next_attempt_at)
        VALUES ($1,$1,$2,$3,1,now(),$4::text::jsonb,'{}','pending',now() - interval '1 day')";
    let too_large = json!({"padding": "x".repeat(1024)}).to_string();
    let result = sqlx::query(insert)
        .bind(id)
        .bind(KIND)
        .bind(population)
        .bind(too_large)
        .execute(pool)
        .await;
    ensure!(
        matches!(result, Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23514"))
    );

    let malformed = json!({"organization_id": Uuid::new_v4(), "unexpected": true}).to_string();
    sqlx::query(insert)
        .bind(id)
        .bind(KIND)
        .bind(population)
        .bind(&malformed)
        .execute(pool)
        .await?;
    ensure!(matches!(
        store.claim_revision_notification().await,
        Err(Reason::Unavailable)
    ));
    let quarantined: bool = sqlx::query_scalar(
        "SELECT status='failed' AND last_error='invalid_notification'
             AND next_attempt_at='infinity'::timestamptz AND locked_by IS NULL
             AND payload_json=$2::text::jsonb
         FROM rustycog_outbox_events WHERE event_id=$1",
    )
    .bind(id)
    .bind(malformed)
    .fetch_one(pool)
    .await?;
    ensure!(quarantined);
    Ok(())
}

async fn seed_other_events(pool: &PgPool, original: Uuid) -> Result<[Uuid; 2]> {
    let ids = [Uuid::new_v4(), Uuid::new_v4()];
    for (id, kind, version) in [(ids[0], "fixture.other", 1), (ids[1], KIND, 2)] {
        sqlx::query(
            "INSERT INTO rustycog_outbox_events
              (id, event_id, event_type, aggregate_id, version, occurred_at,
               payload_json, metadata_json, status, next_attempt_at)
             SELECT $1,$1,$2,aggregate_id,$3,occurred_at,
                payload_json,'{}','pending',now() - interval '1 day'
             FROM rustycog_outbox_events WHERE event_id=$4",
        )
        .bind(id)
        .bind(kind)
        .bind(version)
        .bind(original)
        .execute(pool)
        .await?;
    }
    Ok(ids)
}

async fn check_retry_and_ack(
    first: &Store,
    observer: &PgPool,
    previous: &RevisionClaim,
) -> Result<()> {
    let id = previous.event().event_id();
    let failure: (String, i32, bool, Option<String>) = sqlx::query_as(
        "SELECT status, attempts, next_attempt_at > updated_at, last_error
         FROM rustycog_outbox_events WHERE event_id=$1",
    )
    .bind(id)
    .fetch_one(observer)
    .await?;
    ensure!(failure == ("failed".into(), 2, true, Some("publisher_failed".into())));
    sqlx::query(
        "UPDATE rustycog_outbox_events SET next_attempt_at = clock_timestamp() WHERE event_id=$1",
    )
    .bind(id)
    .execute(observer)
    .await?;
    let retry = claim(first).await?;
    same_event(previous, &retry)?;
    // PostgreSQL acknowledgement mechanics only: no publisher or broker runs here.
    ensure!(first.acknowledge_revision_notification(previous).await == Ok(false));
    ensure!(first.acknowledge_revision_notification(&retry).await == Ok(true));
    ensure!(first.acknowledge_revision_notification(&retry).await == Ok(false));
    ensure!(matches!(
        first.claim_revision_notification().await,
        Ok(None)
    ));
    let state: (String, i32, bool, bool) = sqlx::query_as(
        "SELECT status, attempts, locked_by IS NULL, last_error IS NULL
         FROM rustycog_outbox_events WHERE event_id=$1",
    )
    .bind(id)
    .fetch_one(observer)
    .await?;
    ensure!(state == ("published".into(), 3, true, true));
    Ok(())
}

async fn claim(store: &Store) -> Result<RevisionClaim> {
    match store.claim_revision_notification().await {
        Ok(Some(lease)) => Ok(lease),
        _ => Err(anyhow!("notification not claimable")),
    }
}

fn same_event(original: &RevisionClaim, replay: &RevisionClaim) -> Result<()> {
    let (a, b) = (original.event(), replay.event());
    ensure!(a.event_id() == b.event_id() && a.occurred_at() == b.occurred_at());
    ensure!(a.aggregate_id() == b.aggregate_id() && a.version() == b.version());
    ensure!(a.event_type() == KIND && b.event_type() == KIND && b.metadata().is_empty());
    ensure!(a.to_json()? == b.to_json()?);
    Ok(())
}

pub(super) async fn check_revoked_confirmation(
    store: &Store,
    pool: &PgPool,
    admin: Admin,
    input: &Input,
) -> Result<()> {
    let removed = sqlx::query(
        "DELETE FROM work_connect_control_authority
         WHERE organization_id=$1 AND principal=$2 AND action='confirm'",
    )
    .bind(admin.organization)
    .bind(admin.principal.as_bytes())
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(removed == 1);
    ensure!(store.apply(Authority::Administrator(admin), input).await == Err(Reason::Denied));
    Ok(())
}
