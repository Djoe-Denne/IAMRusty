use anyhow::{anyhow, ensure, Result};
use sqlx::PgPool;
use std::{io::ErrorKind, net::TcpListener, time::Duration};
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        export_fingerprint, Activity, Admin, AdminPrincipal, Authority, Binding, Cause, Control,
        Coverage, Cut, Directory, DirectoryRevision, Envelope, Head, Input, Issue, Observation,
        Order, Outcome, PersonKey, Position, Reason, Receipt, Report, Review, Snapshot, Withdrawal,
    },
};
use work_connect_infra::{
    repository::{OpenLdapAttempt, OpenLdapWork, RunOutcome, Store},
    OpenLdapExport, SealedExport,
};
use zeroize::Zeroizing;

use super::{
    fixtures::{certificates, openldap::sealed, Lab},
    provisioning_claims::{initial, seed_fence},
};

#[tokio::test]
#[serial_test::serial]
async fn sealed_openldap_run_retries_partial_and_publishes_exactly_once() -> Result<()> {
    let mut lab = Lab::new();
    let result = Box::pin(verify_publication(&mut lab)).await;
    lab.close().await?;
    result
}

#[tokio::test]
#[serial_test::serial]
async fn openldap_run_writer_fences_expired_attempts_and_same_cursor_new_revision() -> Result<()> {
    let mut lab = Lab::new();
    let result = Box::pin(verify_lease(&mut lab)).await;
    lab.close().await?;
    result
}

#[tokio::test]
#[serial_test::serial]
async fn sealed_empty_openldap_review_reports_confirmation_and_supersession() -> Result<()> {
    let mut lab = Lab::new();
    let result = Box::pin(verify_empty_review(&mut lab)).await;
    lab.close().await?;
    result
}

async fn writer(lab: &mut Lab) -> Result<(Store, PgPool, Head, Admin)> {
    let url = lab.writer().await?;
    let store = Store::connect(&url).await?;
    let pool = PgPool::connect(&url).await?;
    let principal = AdminPrincipal::from_verified("https://claims.example", Uuid::new_v4())
        .ok_or_else(|| anyhow!("invalid fixture identity"))?;
    let request = initial(principal);
    seed_fence(&pool, request.admin).await?;
    let head = store
        .claim(Authority::Administrator(request.admin), &request)
        .await
        .map_err(|why| anyhow!("test binding unavailable: {why:?}"))?;
    Ok((store, pool, head, request.admin))
}

async fn verify_publication(lab: &mut Lab) -> Result<()> {
    let (store, pool, head, _) = writer(lab).await?;
    let peer = sealed::start(lab).await?;
    let expected = peer.expected(head.binding).await?;
    let manifest = SealedExport {
        binding: head.binding,
        export_id: peer.export_id,
        position: Position(1),
        projection: export_fingerprint(head.binding, Position(1), &expected),
    };
    let authority = Authority::Workload(head.binding);
    let limited = peer.reader(head.binding, true)?;
    let full = peer.reader(head.binding, false)?;
    let raw = Cut {
        envelope: Envelope {
            binding: manifest.binding,
            operation: manifest.export_id,
            position: manifest.position,
        },
        run: manifest.export_id,
        base: head.cursor,
        snapshot: expected.clone(),
    };
    ensure!(store.stage(authority, &raw, Coverage::Complete).await == Err(Reason::Denied));
    ensure!(store.apply(authority, &Input::FinishCut(raw)).await == Err(Reason::Denied));
    peer.verify_restricted_search().await?;
    let incomplete = store
        .process_openldap_run(authority, &manifest, &limited)
        .await
        .map_err(|why| anyhow!("partial run did not record its report: {why:?}"))?;
    ensure!(incomplete.outcome == RunOutcome::Incomplete(Issue::Visibility));
    ensure!(
        incomplete.published_cursor == head.cursor
            && incomplete.published_revision == head.revision
    );
    ensure!(store.read_openldap_report(authority, &manifest).await == Ok(Some(incomplete)));
    ensure!(
        store
            .read_openldap_report(Authority::Denied, &manifest)
            .await
            == Err(Reason::Denied)
    );
    no_publication(&pool).await?;
    check_finalization_rollback(&store, &pool, authority, &manifest, &full).await?;

    let confirmed = store
        .process_openldap_run(authority, &manifest, &full)
        .await
        .map_err(|why| anyhow!("exact manifest could not publish: {why:?}"))?;
    ensure!(confirmed.run == manifest.export_id);
    ensure!(
        confirmed.published_cursor == Position(1)
            && confirmed.published_revision == DirectoryRevision(1)
    );
    let RunOutcome::Published(report) = confirmed.outcome else {
        return Err(anyhow!("complete initial export must publish"));
    };
    ensure!(
        report.revision == DirectoryRevision(1) && report.counts.people == expected.people.len()
    );
    let (listener, disconnected) = unserved_reader(head.binding)?;
    ensure!(
        tokio::time::timeout(
            Duration::from_secs(3),
            store.process_openldap_run(authority, &manifest, &disconnected)
        )
        .await?
            == Ok(confirmed)
    );
    ensure_no_peer_contact(&listener)?;
    ensure!(store.read_openldap_report(authority, &manifest).await == Ok(Some(confirmed)));
    check_published(&pool, &manifest, &expected, report).await?;
    pool.close().await;
    Ok(())
}

async fn check_finalization_rollback(
    store: &Store,
    pool: &PgPool,
    authority: Authority,
    manifest: &SealedExport,
    full: &OpenLdapExport,
) -> Result<()> {
    sqlx::query(
        "ALTER TABLE work_connect_openldap_runs ADD CONSTRAINT fixture_report_rejected
                 CHECK (outcome IS NULL OR outcome NOT LIKE '%Published%')",
    )
    .execute(pool)
    .await?;
    ensure!(
        store.process_openldap_run(authority, manifest, full).await == Err(Reason::Unavailable)
    );
    no_publication(pool).await?;
    let pending = store
        .read_openldap_report(authority, manifest)
        .await
        .map_err(|why| anyhow!("run report not readable: {why:?}"))?;
    ensure!(pending.is_some_and(|report| report.outcome == RunOutcome::Reading));
    sqlx::query("ALTER TABLE work_connect_openldap_runs DROP CONSTRAINT fixture_report_rejected")
        .execute(pool)
        .await?;
    expire_lease(pool, manifest).await?;
    sqlx::raw_sql(
        "CREATE FUNCTION fixture_expire_openldap_run() RETURNS trigger AS $$
         BEGIN
            UPDATE work_connect_openldap_runs
            SET lease_until=clock_timestamp()-interval '1 second'
            WHERE organization_id=(NEW.payload_json->>'organization_id')::uuid AND attempt IS NOT NULL;
            RETURN NEW;
         END; $$ LANGUAGE plpgsql;
         CREATE TRIGGER fixture_expire_openldap_run AFTER INSERT ON rustycog_outbox_events
         FOR EACH ROW EXECUTE FUNCTION fixture_expire_openldap_run()",
    )
    .execute(pool)
    .await?;
    ensure!(store.process_openldap_run(authority, manifest, full).await == Err(Reason::Stale));
    no_publication(pool).await?;
    sqlx::raw_sql(
        "DROP TRIGGER fixture_expire_openldap_run ON rustycog_outbox_events;
         DROP FUNCTION fixture_expire_openldap_run()",
    )
    .execute(pool)
    .await?;
    expire_lease(pool, manifest).await?;
    Ok(())
}

async fn verify_lease(lab: &mut Lab) -> Result<()> {
    let (store, pool, head, _) = writer(lab).await?;
    // PostgreSQL-only lease oracle. No export or snapshot is manufactured.
    let manifest = SealedExport {
        binding: head.binding,
        export_id: Uuid::new_v4(),
        position: Position(1),
        projection: [0x11; 32],
    };
    let authority = Authority::Workload(head.binding);
    let first = lease(&store, authority, &manifest).await?;
    ensure!(matches!(
        store.claim_openldap_run(authority, &manifest).await,
        Err(Reason::Conflict)
    ));
    let another_export = SealedExport {
        export_id: Uuid::new_v4(),
        ..manifest
    };
    ensure!(matches!(
        store.claim_openldap_run(authority, &another_export).await,
        Err(Reason::Conflict)
    ));
    let changed = SealedExport {
        projection: [0x22; 32],
        ..manifest
    };
    expire_lease(&pool, &manifest).await?;
    let (listener, disconnected) = unserved_reader(head.binding)?;
    ensure!(
        tokio::time::timeout(
            Duration::from_secs(3),
            store.finish_openldap_run(authority, first, &disconnected),
        )
        .await?
            == Err(Reason::Stale)
    );
    ensure_no_peer_contact(&listener)?;
    // At this point no attempt is live. A conflict specifically checks intent.
    ensure!(matches!(
        store.claim_openldap_run(authority, &changed).await,
        Err(Reason::Conflict)
    ));
    let replaced = lease(&store, authority, &manifest).await?;
    expire_lease(&pool, &manifest).await?;
    let replacement = lease(&store, authority, &manifest).await?;
    ensure!(
        tokio::time::timeout(
            Duration::from_secs(3),
            store.finish_openldap_run(authority, replaced, &disconnected),
        )
        .await?
            == Err(Reason::Stale)
    );
    ensure_no_peer_contact(&listener)?;
    let progress = store
        .interrupt_openldap_run(authority, replacement)
        .await
        .map_err(|why| anyhow!("replacement did not own the writer lease: {why:?}"))?;
    ensure!(progress.outcome == RunOutcome::Incomplete(Issue::Interrupted));
    no_publication(&pool).await?;
    let third = lease(&store, authority, &manifest).await?;
    // Model a writer publication that changes only the directory revision.
    sqlx::query(
        "UPDATE work_connect_provisioning_heads SET directory_revision=1 WHERE organization_id=$1",
    )
    .bind(manifest.binding.scope.organization)
    .execute(&pool)
    .await?;
    let report = store
        .read_openldap_report(authority, &manifest)
        .await
        .map_err(|why| anyhow!("stale report unavailable: {why:?}"))?;
    ensure!(report.is_some_and(
        |report| report.outcome == RunOutcome::Stale && report.published_cursor == head.cursor
    ));
    ensure!(store.interrupt_openldap_run(authority, third).await == Err(Reason::Stale));
    expire_lease(&pool, &manifest).await?;
    ensure!(store.read_openldap_report(authority, &manifest).await == Ok(report));
    ensure!(matches!(
        store.claim_openldap_run(authority, &manifest).await,
        Err(Reason::Stale)
    ));
    pool.close().await;
    Ok(())
}

async fn verify_empty_review(lab: &mut Lab) -> Result<()> {
    let (store, pool, head, admin) = writer(lab).await?;
    let binding = head.binding;
    let authority = Authority::Workload(binding);
    let initial = sealed::start(lab).await?;
    let observed = initial.expected(binding).await?;
    let manifest = sealed_manifest(binding, initial.export_id, Position(1), &observed);
    let reader = initial.reader(binding, false)?;
    ensure!(matches!(
        store.process_openldap_run(authority, &manifest, &reader).await,
        Ok(report) if matches!(report.outcome, RunOutcome::Published(_))
    ));

    let first = Box::pin(stage_empty(lab, &store, binding, Position(2))).await?;
    let later = Box::pin(stage_empty(lab, &store, binding, Position(3))).await?;
    let published = confirm_empty(&store, &pool, admin, &first).await?;
    ensure!(published.counts.withdrawals > 0);

    let (listener, disconnected) = unserved_reader(binding)?;
    for (manifest, expected) in [
        (first, RunOutcome::Published(published)),
        (later, RunOutcome::Superseded),
    ] {
        let report = store
            .read_openldap_report(authority, &manifest)
            .await
            .map_err(|why| anyhow!("empty review report failed: {why:?}"))?;
        ensure!(report.is_some_and(|report| report.outcome == expected));
        ensure!(
            tokio::time::timeout(
                Duration::from_secs(3),
                store.process_openldap_run(authority, &manifest, &disconnected)
            )
            .await?
            .map(Some)
                == Ok(report)
        );
    }
    ensure_no_peer_contact(&listener)?;
    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM rustycog_outbox_events")
        .fetch_one(&pool)
        .await?;
    ensure!(events == 2);
    pool.close().await;
    Ok(())
}

async fn stage_empty(
    lab: &mut Lab,
    store: &Store,
    binding: Binding,
    position: Position,
) -> Result<SealedExport> {
    let peer = sealed::start_empty(lab).await?;
    peer.verify_empty().await?;
    let empty = sealed_manifest(binding, peer.export_id, position, &Snapshot::default());
    let reader = peer.reader(binding, false)?;
    let result = store
        .process_openldap_run(Authority::Workload(binding), &empty, &reader)
        .await;
    ensure!(
        matches!(result, Ok(progress) if progress.outcome == RunOutcome::PendingReview(DirectoryRevision(1)) && progress.published_cursor == Position(1))
    );
    Ok(empty)
}

async fn confirm_empty(
    store: &Store,
    pool: &PgPool,
    admin: Admin,
    manifest: &SealedExport,
) -> Result<Report> {
    sqlx::query(
        "INSERT INTO work_connect_control_authority (organization_id,principal,fence,action)
         VALUES ($1,$2,$3,'confirm')",
    )
    .bind(admin.organization)
    .bind(admin.principal.as_bytes())
    .bind(i64::try_from(admin.fence)?)
    .execute(pool)
    .await?;
    let recorded: String = sqlx::query_scalar(
        "SELECT receipt FROM work_connect_snapshot_reviews WHERE organization_id=$1 AND candidate=$2",
    )
    .bind(admin.organization)
    .bind(manifest.export_id)
    .fetch_one(pool)
    .await?;
    let receipt: Receipt = serde_json::from_str(&recorded)?;
    let command = Input::ConfirmCut(
        Control {
            id: Uuid::new_v4(),
            admin,
        },
        Review {
            digest: receipt.digest,
            revision: DirectoryRevision(1),
        },
        Cut {
            envelope: receipt.envelope,
            run: manifest.export_id,
            base: Position(1),
            snapshot: Snapshot::default(),
        },
    );
    let Ok(Committed::Control(published)) =
        store.apply(Authority::Administrator(admin), &command).await
    else {
        return Err(anyhow!("complete empty cut was not confirmed"));
    };
    Ok(published)
}

fn sealed_manifest(
    binding: Binding,
    export_id: Uuid,
    position: Position,
    expected: &Snapshot,
) -> SealedExport {
    SealedExport {
        binding,
        export_id,
        position,
        projection: export_fingerprint(binding, position, expected),
    }
}

fn unserved_reader(binding: Binding) -> Result<(TcpListener, OpenLdapExport)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = url::Url::parse(&format!("ldaps://{}", listener.local_addr()?))?;
    let tls = certificates(104)?;
    let reader = OpenLdapExport::new(
        binding,
        endpoint,
        sealed::SUFFIX.into(),
        "cn=reader,dc=example,dc=org".into(),
        Zeroizing::new(Uuid::new_v4().simple().to_string()),
        tls.ca.as_bytes(),
    )?;
    Ok((listener, reader))
}

fn ensure_no_peer_contact(listener: &TcpListener) -> Result<()> {
    ensure!(matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock));
    Ok(())
}

async fn lease(
    store: &Store,
    authority: Authority,
    manifest: &SealedExport,
) -> Result<OpenLdapAttempt> {
    match store.claim_openldap_run(authority, manifest).await {
        Ok(OpenLdapWork::Read(attempt)) => Ok(attempt),
        _ => Err(anyhow!("expected a live run attempt")),
    }
}

async fn expire_lease(pool: &PgPool, manifest: &SealedExport) -> Result<()> {
    let rows = sqlx::query(
        "UPDATE work_connect_openldap_runs
         SET lease_until=clock_timestamp()-interval '1 second'
         WHERE organization_id=$1 AND run=$2",
    )
    .bind(manifest.binding.scope.organization)
    .bind(manifest.export_id)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(rows == 1);
    Ok(())
}

async fn no_publication(pool: &PgPool) -> Result<()> {
    let state: (i64, i64, bool) = sqlx::query_as(
        "SELECT source_cursor, directory_revision,
                EXISTS(SELECT 1 FROM work_connect_stages) OR
                EXISTS(SELECT 1 FROM work_connect_receipts) OR
                 EXISTS(SELECT 1 FROM work_connect_directory) OR
                 EXISTS(SELECT 1 FROM work_connect_resources) OR
                EXISTS(SELECT 1 FROM work_connect_snapshot_reviews) OR
                EXISTS(SELECT 1 FROM work_connect_publication_intents) OR
                EXISTS(SELECT 1 FROM rustycog_outbox_events)
         FROM work_connect_provisioning_heads",
    )
    .fetch_one(pool)
    .await?;
    ensure!(state == (0, 0, false));
    Ok(())
}

async fn check_published(
    pool: &PgPool,
    manifest: &SealedExport,
    expected: &Snapshot,
    report: Report,
) -> Result<()> {
    let (directory, receipt, stage, intents, events, scope_matches): (
        String,
        String,
        String,
        i64,
        i64,
        bool,
    ) = sqlx::query_as(
        "SELECT (SELECT directory FROM work_connect_directory),
                    (SELECT receipt FROM work_connect_receipts),
                    (SELECT snapshot FROM work_connect_stages WHERE complete),
                    (SELECT count(*) FROM work_connect_publication_intents),
                    (SELECT count(*) FROM rustycog_outbox_events),
                    EXISTS(SELECT 1 FROM rustycog_outbox_events
                           WHERE aggregate_id=$1 AND payload_json->>'directory_revision'='1')",
    )
    .bind(manifest.binding.scope.population)
    .fetch_one(pool)
    .await?;
    ensure!(intents == 1 && events == 1 && scope_matches);
    ensure!(serde_json::from_str::<Snapshot>(&stage)? == *expected);
    let receipt: Receipt = serde_json::from_str(&receipt)?;
    ensure!(receipt.envelope.operation == manifest.export_id);
    ensure!(receipt.order == Order::Snapshot(manifest.export_id, Position(0)));
    ensure!(receipt.outcome == Outcome::Published(report));
    let directory: Directory = serde_json::from_str(&directory)?;
    ensure!(directory.groups == expected.groups && directory.edges == expected.edges);
    ensure!(directory.people.len() == expected.people.len());
    for (key, entry) in &expected.people {
        let person = directory
            .people
            .get(key)
            .ok_or_else(|| anyhow!("missing published person"))?;
        ensure!(person.attributes == entry.attributes);
        ensure!(
            person.activity
                == if entry.active == Some(true) {
                    Activity::Active(Observation {
                        binding: manifest.binding,
                        position: manifest.position,
                    })
                } else {
                    Activity::Inactive
                }
        );
    }
    check_initial_withdrawal(pool, manifest, expected, report).await?;
    Ok(())
}

async fn check_initial_withdrawal(
    pool: &PgPool,
    manifest: &SealedExport,
    expected: &Snapshot,
    report: Report,
) -> Result<()> {
    let disabled: Vec<_> = expected
        .people
        .iter()
        .filter_map(|(key, entry)| (entry.active == Some(false)).then_some(key))
        .collect();
    let [person] = disabled.as_slice() else {
        return Err(anyhow!("expected one explicitly disabled directory person"));
    };
    ensure!(report.counts.withdrawals == 1);
    let persisted_block: String = sqlx::query_scalar(
        "SELECT block FROM work_connect_resources WHERE organization_id=$1 AND block IS NOT NULL",
    )
    .bind(manifest.binding.scope.organization)
    .fetch_one(pool)
    .await?;
    let withdrawal: Withdrawal = serde_json::from_str(&persisted_block)?;
    ensure!(withdrawal.cause == Cause::Deactivated);
    ensure!(withdrawal.revision == report.revision);
    ensure!(
        withdrawal.observed
            == Observation {
                binding: manifest.binding,
                position: manifest.position
            }
    );
    let journal: String =
        sqlx::query_scalar("SELECT withdrawals FROM work_connect_publication_intents")
            .fetch_one(pool)
            .await?;
    let entries: Vec<(PersonKey, Withdrawal)> = serde_json::from_str(&journal)?;
    ensure!(entries.as_slice() == &[((*person).clone(), withdrawal)]);
    Ok(())
}
