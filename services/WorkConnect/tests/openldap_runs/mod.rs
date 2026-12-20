use anyhow::{anyhow, ensure, Result};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    net::TcpListener,
    time::Duration,
};
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        export_fingerprint, Activity, Admin, AdminPrincipal, Authority, Binding, Cause, Control,
        Counts, Coverage, Cut, Directory, DirectoryRevision, Envelope, Head, Input, Issue, Key,
        Observation, Order, Outcome, PersonKey, Position, Reason, Receipt, Report, Review,
        Snapshot, Withdrawal,
    },
};
use work_connect_infra::{
    repository::{OpenLdapAttempt, OpenLdapWork, RunOutcome, RunReport, Store},
    OpenLdapExport, SealedExport,
};
use zeroize::Zeroizing;

const REMOVED: usize = 33;
const DEACTIVATED: usize = 3;
const HIDDEN: usize = 32;

/// One processed generation, with the independent projection it was built from.
struct Generation {
    manifest: SealedExport,
    expected: Snapshot,
    report: RunReport,
}

use super::{
    fixtures::{certificates, openldap::sealed, Lab},
    provisioning_claims::{initial, seed_fence},
};

mod managed;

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

#[tokio::test]
#[serial_test::serial]
async fn two_sealed_openldap_cuts_keep_identity_and_record_withdrawals() -> Result<()> {
    let mut lab = Lab::new();
    let result = Box::pin(verify_two_cuts(&mut lab)).await;
    lab.close().await?;
    result
}

async fn writer(lab: &mut Lab) -> Result<(Store, PgPool, Head, Admin)> {
    let url = lab.writer().await?;
    claim_writer(&url).await
}

/// One independent organization and binding on an existing writer database.
async fn claim_writer(url: &str) -> Result<(Store, PgPool, Head, Admin)> {
    let store = Store::connect(url).await?;
    let pool = PgPool::connect(url).await?;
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

async fn verify_two_cuts(lab: &mut Lab) -> Result<()> {
    let url = lab.writer().await?;
    let (store, pool, head, _) = claim_writer(&url).await?;
    let (peer_a, spec_a, ids_a) = Box::pin(start_first_generation(lab)).await?;
    let (peer_b, spec_b) = Box::pin(start_second_generation(lab, &ids_a)).await?;

    let first = Box::pin(run_generation(
        &store,
        head.binding,
        &peer_a,
        &spec_a,
        Position(1),
    ))
    .await?;
    let registry_a = registry(&pool, head.binding).await?;
    check_first_generation(&pool, head.binding, &first, &registry_a).await?;
    let second = Box::pin(run_generation(
        &store,
        head.binding,
        &peer_b,
        &spec_b,
        Position(2),
    ))
    .await?;
    let registry_b = registry(&pool, head.binding).await?;
    check_second_generation(
        &pool,
        head.binding,
        &first,
        &second,
        &registry_a,
        &registry_b,
        &ids_a,
    )
    .await?;

    // Independent writer baseline: a restricted reader cannot complete B.
    let (other, _, baseline, _) = claim_writer(&url).await?;
    let published = Box::pin(run_generation(
        &other,
        baseline.binding,
        &peer_a,
        &spec_a,
        Position(1),
    ))
    .await?;
    let before = registry(&pool, baseline.binding).await?;
    let blocked = Box::pin(run_restricted_generation(
        &other,
        baseline.binding,
        &peer_b,
        &spec_b,
        Position(2),
    ))
    .await?;
    check_blocked_generation(&pool, baseline.binding, &published, &before, &blocked).await?;
    ensure!(
        other
            .read_openldap_report(Authority::Workload(baseline.binding), &blocked.manifest)
            .await
            == Ok(Some(blocked.report))
    );
    pool.close().await;
    Ok(())
}

fn first_spec() -> sealed::Spec {
    sealed::Spec {
        people: (0..sealed::PEOPLE)
            .map(|index| sealed::Person {
                dn: sealed::person_dn(index),
                uid: format!("p-{index}"),
                cn: format!("Person {index}"),
                active: true,
                uuid: None,
            })
            .collect(),
        group: Some(sealed::Group {
            dn: format!("cn=Build Team,{}", sealed::SUFFIX),
            cn: "Build Team".into(),
            members: vec![sealed::person_dn(0), sealed::person_dn(1)],
            uuid: None,
        }),
        hidden: None,
    }
}

/// Second generation: carried UUIDs, renamed person and group, replaced member,
/// one explicit deactivation, one omitted person and one hidden person.
fn second_spec(ids: &BTreeMap<String, Uuid>) -> sealed::Spec {
    let carried = |dn: String| ids.get(&dn).copied();
    sealed::Spec {
        people: (0..sealed::PEOPLE)
            .filter(|index| *index != REMOVED)
            .map(|index| sealed::Person {
                dn: sealed::person_dn(index),
                uid: format!("p-{index}"),
                cn: if index == 0 {
                    "Alex Martin".to_owned()
                } else {
                    format!("Person {index}")
                },
                active: index != DEACTIVATED,
                uuid: carried(sealed::person_dn(index)),
            })
            .collect(),
        group: Some(sealed::Group {
            dn: format!("cn=Platform Team,{}", sealed::SUFFIX),
            cn: "Platform Team".into(),
            members: vec![sealed::person_dn(0), sealed::person_dn(2)],
            uuid: carried(format!("cn=Build Team,{}", sealed::SUFFIX)),
        }),
        hidden: Some(sealed::person_dn(HIDDEN)),
    }
}

async fn start_first_generation(
    lab: &mut Lab,
) -> Result<(sealed::Peer, sealed::Spec, BTreeMap<String, Uuid>)> {
    let spec = first_spec();
    let peer = sealed::start_spec(lab, &spec).await?;
    let ids = peer.ids(&spec).await?;
    ensure!(ids.len() == sealed::PEOPLE + 1);
    Ok((peer, spec, ids))
}

async fn start_second_generation(
    lab: &mut Lab,
    ids: &BTreeMap<String, Uuid>,
) -> Result<(sealed::Peer, sealed::Spec)> {
    let spec = second_spec(ids);
    let peer = sealed::start_spec(lab, &spec).await?;
    // The restricted search still succeeds, with one person less.
    peer.verify_restricted_count(sealed::PEOPLE - 2).await?;
    peer.verify_absent(&sealed::person_dn(REMOVED)).await?;
    let actual = peer.ids(&spec).await?;
    for person in &spec.people {
        ensure!(actual.get(&person.dn) == person.uuid.as_ref());
    }
    let group = spec
        .group
        .as_ref()
        .ok_or_else(|| anyhow!("second generation has no group"))?;
    ensure!(actual.get(&group.dn) == group.uuid.as_ref());
    Ok((peer, spec))
}

async fn run_generation(
    store: &Store,
    binding: Binding,
    peer: &sealed::Peer,
    spec: &sealed::Spec,
    position: Position,
) -> Result<Generation> {
    let expected = peer.expected_for(binding, spec).await?;
    let manifest = sealed_manifest(binding, peer.export_id, position, &expected);
    let reader = peer.reader(binding, false)?;
    let report = store
        .process_openldap_run(Authority::Workload(binding), &manifest, &reader)
        .await
        .map_err(|why| anyhow!("complete generation did not process: {why:?}"))?;
    Ok(Generation {
        manifest,
        expected,
        report,
    })
}

/// Same approved manifest, deliberately narrower directory credential.
async fn run_restricted_generation(
    store: &Store,
    binding: Binding,
    peer: &sealed::Peer,
    spec: &sealed::Spec,
    position: Position,
) -> Result<Generation> {
    let expected = peer.expected_for(binding, spec).await?;
    let manifest = sealed_manifest(binding, peer.export_id, position, &expected);
    let reader = peer.reader(binding, true)?;
    let report = store
        .process_openldap_run(Authority::Workload(binding), &manifest, &reader)
        .await
        .map_err(|why| anyhow!("restricted generation did not record a report: {why:?}"))?;
    Ok(Generation {
        manifest,
        expected,
        report,
    })
}

async fn check_first_generation(
    pool: &PgPool,
    binding: Binding,
    generation: &Generation,
    registry: &BTreeMap<String, (Uuid, Option<String>)>,
) -> Result<()> {
    let RunOutcome::Published(report) = generation.report.outcome else {
        return Err(anyhow!("the first complete cut must publish"));
    };
    ensure!(report.revision == DirectoryRevision(1));
    ensure!(
        report.counts
            == Counts {
                people: sealed::PEOPLE,
                groups: 1,
                edges: 2,
                withdrawals: 0
            }
    );
    ensure!(
        generation.report.published_cursor == Position(1)
            && generation.report.published_revision == DirectoryRevision(1)
    );
    let view = directory_view(pool, binding).await?;
    ensure!(view.people.len() == sealed::PEOPLE);
    ensure!(view.groups == generation.expected.groups && view.edges == generation.expected.edges);
    ensure!(registry.len() == sealed::PEOPLE + 1);
    ensure!(registry.values().all(|(_, block)| block.is_none()));
    ensure!(evidence(pool, binding).await? == (1, 1, 1, 1, 1));
    Ok(())
}

async fn check_second_generation(
    pool: &PgPool,
    binding: Binding,
    first: &Generation,
    second: &Generation,
    before: &BTreeMap<String, (Uuid, Option<String>)>,
    after: &BTreeMap<String, (Uuid, Option<String>)>,
    ids: &BTreeMap<String, Uuid>,
) -> Result<()> {
    let RunOutcome::Published(report) = second.report.outcome else {
        return Err(anyhow!("the second complete cut must publish"));
    };
    ensure!(report.revision == DirectoryRevision(2));
    ensure!(
        report.counts
            == Counts {
                people: sealed::PEOPLE,
                groups: 1,
                edges: 2,
                withdrawals: 2
            }
    );
    ensure!(
        second.report.published_cursor == Position(2)
            && second.report.published_revision == DirectoryRevision(2)
    );
    let removed = PersonKey(binding.scope, Key::Ldap(ids[&sealed::person_dn(REMOVED)]));
    let before_keys: BTreeSet<_> = first.expected.people.keys().cloned().collect();
    let after_keys: BTreeSet<_> = second.expected.people.keys().cloned().collect();
    ensure!(before_keys.len() == sealed::PEOPLE && after_keys.len() == sealed::PEOPLE - 1);
    ensure!(
        after_keys
            == before_keys
                .iter()
                .filter(|key| **key != removed)
                .cloned()
                .collect()
    );
    let view = directory_view(pool, binding).await?;
    ensure!(view.people.len() == sealed::PEOPLE - 1 && !view.people.contains_key(&removed));
    ensure!(view.groups == second.expected.groups && view.edges == second.expected.edges);
    ensure!(evidence(pool, binding).await? == (2, 2, 2, 2, 2));
    check_second_receipt(pool, binding, second, report).await?;
    check_second_registry(pool, binding, second, before, after, ids, report).await?;
    Ok(())
}

async fn check_second_receipt(
    pool: &PgPool,
    binding: Binding,
    generation: &Generation,
    report: Report,
) -> Result<()> {
    let recorded: String = sqlx::query_scalar(
        "SELECT receipt FROM work_connect_receipts
         WHERE organization_id=$1 AND population_id=$2 AND source_position=2",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .fetch_one(pool)
    .await?;
    let receipt: Receipt = serde_json::from_str(&recorded)?;
    ensure!(receipt.envelope.operation == generation.manifest.export_id);
    ensure!(
        receipt.order == Order::Snapshot(generation.manifest.export_id, Position(1))
            && receipt.outcome == Outcome::Published(report)
    );
    let event: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM rustycog_outbox_events
         WHERE aggregate_id=$1 AND payload_json->>'directory_revision'='2')",
    )
    .bind(binding.scope.population)
    .fetch_one(pool)
    .await?;
    ensure!(event);
    Ok(())
}

async fn check_second_registry(
    pool: &PgPool,
    binding: Binding,
    second: &Generation,
    before: &BTreeMap<String, (Uuid, Option<String>)>,
    after: &BTreeMap<String, (Uuid, Option<String>)>,
    ids: &BTreeMap<String, Uuid>,
    report: Report,
) -> Result<()> {
    ensure!(before.len() == sealed::PEOPLE + 1 && after.len() == sealed::PEOPLE + 1);
    for (key, (id, _)) in before {
        ensure!(after.get(key).map(|(current, _)| current) == Some(id));
    }
    let observed = Observation {
        binding,
        position: second.manifest.position,
    };
    let removed = block_of(after, &Key::Ldap(ids[&sealed::person_dn(REMOVED)]))?
        .ok_or_else(|| anyhow!("the omitted person kept no block"))?;
    ensure!(removed.cause == Cause::Absent && removed.observed == observed);
    let deactivated = block_of(after, &Key::Ldap(ids[&sealed::person_dn(DEACTIVATED)]))?
        .ok_or_else(|| anyhow!("the deactivated person kept no block"))?;
    ensure!(deactivated.cause == Cause::Deactivated && deactivated.revision == report.revision);
    // Losing an edge is not a person withdrawal.
    ensure!(block_of(after, &Key::Ldap(ids[&sealed::person_dn(1)]))?.is_none());
    let journal = withdrawals(pool, binding, 2).await?;
    let scope = binding.scope;
    ensure!(journal.len() == 2);
    ensure!(
        journal[&PersonKey(scope, Key::Ldap(ids[&sealed::person_dn(DEACTIVATED)]))].cause
            == Cause::Deactivated
    );
    ensure!(
        journal[&PersonKey(scope, Key::Ldap(ids[&sealed::person_dn(REMOVED)]))].cause
            == Cause::Absent
    );
    Ok(())
}

async fn check_blocked_generation(
    pool: &PgPool,
    binding: Binding,
    published: &Generation,
    before: &BTreeMap<String, (Uuid, Option<String>)>,
    blocked: &Generation,
) -> Result<()> {
    ensure!(blocked.report.outcome == RunOutcome::Incomplete(Issue::Visibility));
    ensure!(
        blocked.report.published_cursor == Position(1)
            && blocked.report.published_revision == DirectoryRevision(1)
    );
    let view = directory_view(pool, binding).await?;
    ensure!(view.people.len() == sealed::PEOPLE);
    ensure!(view.groups == published.expected.groups && view.edges == published.expected.edges);
    // No new stage, receipt, operation, journal entry or event, and no new ID.
    ensure!(registry(pool, binding).await? == *before);
    ensure!(evidence(pool, binding).await? == (1, 1, 1, 1, 1));
    Ok(())
}

fn block_of(
    registry: &BTreeMap<String, (Uuid, Option<String>)>,
    key: &Key,
) -> Result<Option<Withdrawal>> {
    let name = serde_json::to_string(key)?;
    let Some((_, Some(block))) = registry.get(&name) else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_str(block)?))
}

async fn registry(
    pool: &PgPool,
    binding: Binding,
) -> Result<BTreeMap<String, (Uuid, Option<String>)>> {
    let rows: Vec<(String, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT stable_key, resource_id, block FROM work_connect_resources
         WHERE organization_id=$1 AND population_id=$2 AND source_id=$3",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(binding.scope.source)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(key, id, block)| (key, (id, block)))
        .collect())
}

async fn directory_view(pool: &PgPool, binding: Binding) -> Result<Directory> {
    let recorded: String =
        sqlx::query_scalar("SELECT directory FROM work_connect_directory WHERE organization_id=$1")
            .bind(binding.scope.organization)
            .fetch_one(pool)
            .await?;
    Ok(serde_json::from_str(&recorded)?)
}

/// Stages, receipts, operations, journal entries and outbox events.
async fn evidence(pool: &PgPool, binding: Binding) -> Result<(i64, i64, i64, i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT (SELECT count(*) FROM work_connect_stages WHERE organization_id=$1 AND population_id=$2),
                (SELECT count(*) FROM work_connect_receipts WHERE organization_id=$1 AND population_id=$2),
                (SELECT count(*) FROM work_connect_operations WHERE organization_id=$1 AND population_id=$2),
                (SELECT count(*) FROM work_connect_publication_intents WHERE organization_id=$1 AND population_id=$2),
                (SELECT count(*) FROM rustycog_outbox_events WHERE aggregate_id=$2)",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .fetch_one(pool)
    .await?)
}

async fn withdrawals(
    pool: &PgPool,
    binding: Binding,
    revision: u64,
) -> Result<BTreeMap<PersonKey, Withdrawal>> {
    let recorded: String = sqlx::query_scalar(
        "SELECT withdrawals FROM work_connect_publication_intents
         WHERE organization_id=$1 AND population_id=$2 AND revision=$3",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(i64::try_from(revision)?)
    .fetch_one(pool)
    .await?;
    let entries: Vec<(PersonKey, Withdrawal)> = serde_json::from_str(&recorded)?;
    Ok(entries.into_iter().collect())
}
