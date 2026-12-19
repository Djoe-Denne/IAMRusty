mod notifications;

use anyhow::{anyhow, ensure, Result};
use sqlx::PgPool;
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        Admin, AdminPrincipal, Attributes, Authority, Binding, Cause, Claim, Control, Counts,
        Coverage, Cut, Delta, DirectoryRevision, Edge, Entry, Envelope, GroupKey, Input, Issue,
        Key, Mutation, Observation, Outcome, PersonKey, Position, Reason, Receipt, Recovery,
        Report, Review, ScimId, Scope, Snapshot, SourceKind, TargetEvidence, Withdrawal,
    },
};
use work_connect_infra::repository::Store;

use super::{initial, seed_fence, Lab};

#[tokio::test]
#[serial_test::serial]
async fn ordered_publication_survives_reconnect_and_fences_reviews() -> Result<()> {
    let mut lab = Lab::new();
    let result = exercise(&mut lab).await;
    lab.close().await?;
    result
}

fn envelope(binding: Binding, position: u64) -> Envelope {
    Envelope {
        binding,
        operation: Uuid::new_v4(),
        position: Position(position),
    }
}

fn person(binding: Binding) -> PersonKey {
    PersonKey(
        binding.scope,
        Key::Scim(ScimId::new(&format!("fixture-person-{}", binding.scope.source)).unwrap()),
    )
}

fn change(binding: Binding, position: u64, active: bool) -> Delta {
    Delta {
        envelope: envelope(binding, position),
        predecessor: Some(Position(position - 1)),
        changes: vec![Mutation::Status(person(binding), active)],
    }
}

async fn exercise(lab: &mut Lab) -> Result<()> {
    let url = lab.writer().await?;
    let store = Store::connect(&url).await?;
    let pool = PgPool::connect(&url).await?;
    let principal = AdminPrincipal::from_verified("https://claims.example", Uuid::new_v4())
        .ok_or_else(|| anyhow!("invalid fixture identity"))?;
    let request = Claim {
        kind: SourceKind::Scim,
        ..initial(principal)
    };
    seed_fence(&pool, request.admin).await?;
    reject_nil_population(&store, &pool, request).await?;
    let head = store
        .claim(Authority::Administrator(request.admin), &request)
        .await
        .map_err(|why| anyhow!("claim failed: {why:?}"))?;
    let binding = head.binding;
    let workload = Authority::Workload(binding);
    initial_cut(&store, binding).await?;
    notifications::check_first_event(&pool, binding).await?;
    let staged = interrupted_cut(&store, binding).await?;
    let later = change(binding, 3, true);
    let pending = store.apply(workload, &Input::Delta(later.clone())).await;
    ensure!(matches!(pending, Ok(Committed::Source(r)) if r.outcome == Outcome::PendingGap));
    let mut fork = change(binding, 4, true);
    fork.predecessor = Some(Position(1));
    ensure!(store.apply(workload, &Input::Delta(fork)).await == Err(Reason::Conflict));
    let off = change(binding, 2, false);
    let withdrawal = store.apply(workload, &Input::Delta(off.clone())).await;
    ensure!(
        matches!(withdrawal, Ok(Committed::Source(r)) if matches!(r.outcome, Outcome::Published(_)))
    );
    ensure!(store.apply(workload, &Input::FinishCut(staged)).await == Err(Reason::Stale));
    check_state(&pool, 2, 2, true).await?;
    drop(store);
    let restarted = Store::connect(&url).await?;
    let retry = Input::Delta(later);
    ensure!(restarted.apply(workload, &retry).await == pending);
    ensure!(restarted.apply(Authority::Denied, &retry).await == Err(Reason::Denied));
    let drained = restarted.drain_next(workload).await;
    ensure!(matches!(drained, Ok(Some(r)) if matches!(r.outcome, Outcome::Published(_))));
    ensure!(restarted.drain_next(workload).await == Ok(None));
    let mut alias = off;
    alias.envelope.operation = Uuid::new_v4();
    ensure!(
        restarted
            .apply(workload, &Input::Delta(alias.clone()))
            .await
            == withdrawal
    );
    let mut reuse = change(binding, 4, false);
    reuse.envelope.operation = alias.envelope.operation;
    ensure!(restarted.apply(workload, &Input::Delta(reuse)).await == Err(Reason::Conflict));
    ensure!(
        restarted
            .apply(workload, &Input::Delta(change(binding, 2, true)))
            .await
            == Err(Reason::Conflict)
    );
    check_state(&pool, 3, 3, true).await?;
    recovery(&restarted, &pool, request.admin, binding).await?;
    let prior = Uuid::new_v4();
    sqlx::query(
        "UPDATE work_connect_resources SET target_reference = $1,
                 association_revision = 7 WHERE organization_id = $2 AND is_person",
    )
    .bind(prior)
    .bind(binding.scope.organization)
    .execute(&pool)
    .await?;
    let peer = Store::connect(&url).await?;
    empty_review(&restarted, &peer, &pool, request.admin, binding).await?;
    pool.close().await;
    let pool = PgPool::connect(&url).await?;
    persisted_intents(&pool, binding, prior).await?;
    scim_retries(&restarted, &pool, principal).await?;
    reserved_ids(&restarted, &pool, principal).await?;
    review_does_not_reserve_position(&restarted, &pool, principal).await?;
    pool.close().await;
    Ok(())
}

async fn reject_nil_population(store: &Store, pool: &PgPool, request: Claim) -> Result<()> {
    let invalid = Claim {
        scope: Scope {
            population: Uuid::nil(),
            ..request.scope
        },
        ..request
    };
    ensure!(
        store
            .claim(Authority::Administrator(request.admin), &invalid)
            .await
            == Err(Reason::Conflict)
    );
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT count(*) FROM work_connect_provisioning_bindings WHERE organization_id=$1),
             (SELECT count(*) FROM work_connect_provisioning_heads WHERE organization_id=$1)",
    )
    .bind(request.scope.organization)
    .fetch_one(pool)
    .await?;
    ensure!(counts == (0, 0));
    Ok(())
}

async fn review_does_not_reserve_position(
    store: &Store,
    pool: &PgPool,
    principal: AdminPrincipal,
) -> Result<()> {
    let request = Claim {
        kind: SourceKind::Scim,
        ..initial(principal)
    };
    let admin = Authority::Administrator(request.admin);
    seed_fence(pool, request.admin).await?;
    seed_control_fences(pool, request.admin).await?;
    let head = store
        .claim(admin, &request)
        .await
        .map_err(|why| anyhow!("second test population claim failed: {why:?}"))?;
    let binding = head.binding;
    let workload = Authority::Workload(binding);
    initial_cut(store, binding).await?;

    let (superseded, old) = review_candidate(store, binding, 3, 1).await?;
    let (cut, candidate) = review_candidate(store, binding, 2, 1).await?;
    let finish = Input::FinishCut(cut.clone());
    let Outcome::PendingReview(revision) = candidate.outcome else {
        return Err(anyhow!("complete empty cut did not require a review"));
    };
    let mut off = change(binding, 2, false);
    off.envelope.operation = cut.envelope.operation;
    ensure!(store.apply(workload, &Input::Delta(off)).await == Err(Reason::Conflict));

    let deactivate = Input::Delta(change(binding, 2, false));
    let published = store.apply(workload, &deactivate).await;
    ensure!(
        matches!(published, Ok(Committed::Source(r)) if matches!(r.outcome, Outcome::Published(_)))
    );
    ensure!(store.apply(workload, &deactivate).await == published);
    ensure!(matches!(
        store.apply(workload, &finish).await,
        Ok(Committed::Source(r)) if r.outcome == Outcome::Superseded && r.envelope == candidate.envelope
    ));
    let control = Control {
        id: Uuid::new_v4(),
        admin: request.admin,
    };
    let review = Review {
        digest: candidate.digest,
        revision,
    };
    ensure!(
        store
            .apply(admin, &Input::ConfirmCut(control, review, cut))
            .await
            == Err(Reason::Stale)
    );
    let intents: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM work_connect_publication_intents WHERE organization_id = $1 AND revision = 2",
    )
    .bind(binding.scope.organization)
    .fetch_one(pool)
    .await?;
    ensure!(intents == 1);

    let (_fresh, new) = review_candidate(store, binding, 3, 2).await?;
    ensure!(new.outcome == Outcome::PendingReview(DirectoryRevision(2)));
    ensure!(matches!(
        store.apply(workload, &Input::FinishCut(superseded)).await,
        Ok(Committed::Source(r)) if r.outcome == Outcome::Superseded && r.envelope == old.envelope
    ));
    Ok(())
}

async fn review_candidate(
    store: &Store,
    binding: Binding,
    position: u64,
    base: u64,
) -> Result<(Cut, Receipt)> {
    let mut envelope = envelope(binding, position);
    envelope.operation = Uuid::new_v4();
    let cut = Cut {
        envelope,
        run: Uuid::new_v4(),
        base: Position(base),
        snapshot: Snapshot::default(),
    };
    let workload = Authority::Workload(binding);
    ensure!(store.stage(workload, &cut, Coverage::Complete).await == Ok(()));
    let Ok(Committed::Source(candidate)) =
        store.apply(workload, &Input::FinishCut(cut.clone())).await
    else {
        return Err(anyhow!(
            "complete empty cut did not receive a review receipt"
        ));
    };
    ensure!(matches!(candidate.outcome, Outcome::PendingReview(_)));
    Ok((cut, candidate))
}

async fn interrupted_cut(store: &Store, binding: Binding) -> Result<Cut> {
    let actor = Authority::Workload(binding);
    let mut cut = Cut {
        envelope: envelope(binding, 6),
        base: Position(1),
        run: Uuid::new_v4(),
        snapshot: Snapshot::default(),
    };
    let entry = Entry {
        attributes: Attributes::new(b"observed").ok_or_else(|| anyhow!("profile"))?,
        active: Some(true),
    };
    cut.snapshot.people.insert(person(binding), entry.clone());
    ensure!(
        store
            .stage(actor, &cut, Coverage::Incomplete(Issue::Interrupted))
            .await
            == Ok(())
    );
    ensure!(
        store.apply(actor, &Input::FinishCut(cut.clone())).await
            == Err(Reason::Incomplete(Issue::Interrupted))
    );
    let other = PersonKey(
        binding.scope,
        Key::Scim(ScimId::new(&format!("fixture-other-{}", binding.scope.source)).unwrap()),
    );
    cut.snapshot.people.insert(other, entry.clone());
    let mut omitted = cut.clone();
    omitted.snapshot.people.remove(&person(binding));
    ensure!(store.stage(actor, &omitted, Coverage::Complete).await == Err(Reason::Conflict));
    let mut changed = cut.clone();
    changed.snapshot.people.insert(
        person(binding),
        Entry {
            active: Some(false),
            ..entry
        },
    );
    ensure!(store.stage(actor, &changed, Coverage::Complete).await == Err(Reason::Conflict));
    ensure!(store.stage(actor, &cut, Coverage::Complete).await == Ok(()));
    Ok(cut)
}

async fn persisted_intents(pool: &PgPool, binding: Binding, prior: Uuid) -> Result<()> {
    let rows: Vec<(i64, i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT revision, source_cursor, report, withdrawals, lifted_key
         FROM work_connect_publication_intents WHERE organization_id = $1 AND population_id = $2
         AND epoch = $3 AND revision IN (2,4,5) ORDER BY revision",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(i64::try_from(binding.epoch.0)?)
    .fetch_all(pool)
    .await?;
    ensure!(rows.len() == 3);
    for ((revision, cursor, report, withdrawals, lifted), (version, position, cause)) in
        rows.into_iter().zip([
            (2, 2, Some(Cause::Deactivated)),
            (4, 3, None),
            (5, 4, Some(Cause::Absent)),
        ])
    {
        ensure!(u64::try_from(revision)? == version && u64::try_from(cursor)? == position);
        let revision = DirectoryRevision(version);
        let removed = usize::from(cause.is_some());
        let expected = Report {
            revision,
            counts: Counts {
                people: removed,
                withdrawals: removed,
                ..Counts::default()
            },
            unresolved: usize::from(version != 5),
        };
        ensure!(serde_json::from_str::<Report>(&report)? == expected);
        let lift = lifted
            .as_deref()
            .map(serde_json::from_str::<PersonKey>)
            .transpose()?;
        ensure!(lift == (version == 4).then(|| person(binding)));
        let actual: Vec<(PersonKey, Withdrawal)> = serde_json::from_str(&withdrawals)?;
        let expected: Vec<_> = cause
            .into_iter()
            .map(|cause| {
                (
                    person(binding),
                    Withdrawal {
                        cause,
                        observed: Observation {
                            binding,
                            position: Position(position),
                        },
                        revision,
                        prior_target: (version == 5).then_some(TargetEvidence {
                            reference: prior,
                            association_revision: 7,
                        }),
                    },
                )
            })
            .collect();
        ensure!(actual == expected);
    }
    Ok(())
}

async fn scim_binding(store: &Store, pool: &PgPool, principal: AdminPrincipal) -> Result<Binding> {
    let mut request = initial(principal);
    request.kind = SourceKind::Scim;
    seed_fence(pool, request.admin).await?;
    let binding = store
        .claim(Authority::Administrator(request.admin), &request)
        .await
        .map_err(|why| anyhow!("SCIM claim failed: {why:?}"))?
        .binding;
    Ok(binding)
}

fn scim_change(binding: Binding, position: u64, changes: Vec<Mutation>) -> Input {
    Input::Delta(Delta {
        envelope: envelope(binding, position),
        predecessor: Some(Position(position - 1)),
        changes,
    })
}

async fn reserved_ids(store: &Store, pool: &PgPool, principal: AdminPrincipal) -> Result<()> {
    let owner = scim_binding(store, pool, principal).await?;
    let foreign = scim_binding(store, pool, principal).await?;
    let actor = Authority::Workload(owner);
    let key = Key::Scim(ScimId::new("reserved").ok_or_else(|| anyhow!("user"))?);
    let extra = Key::Scim(ScimId::new("another").ok_or_else(|| anyhow!("other"))?);
    let attributes = Attributes::new(b"pending").ok_or_else(|| anyhow!("profile"))?;
    let entry = Entry {
        attributes: attributes.clone(),
        active: Some(true),
    };
    let user = PersonKey(owner.scope, key.clone());
    let create = Mutation::Person(user.clone(), entry.clone());
    let group = GroupKey(
        owner.scope,
        Key::Scim(ScimId::new("drain-only").ok_or_else(|| anyhow!("group"))?),
    );
    let held = scim_change(
        owner,
        3,
        vec![create.clone(), Mutation::Group(group, attributes.clone())],
    );
    let pending = store.apply(actor, &held).await;
    ensure!(matches!(pending, Ok(Committed::Source(r)) if r.outcome == Outcome::PendingGap));
    for position in [1, 2] {
        let attempt = scim_change(
            foreign,
            position,
            vec![
                Mutation::Person(PersonKey(foreign.scope, extra.clone()), entry.clone()),
                Mutation::Person(PersonKey(foreign.scope, key.clone()), entry.clone()),
            ],
        );
        ensure!(store.apply(Authority::Workload(foreign), &attempt).await == Err(Reason::Conflict));
    }
    let wrong_kind = scim_change(
        owner,
        1,
        vec![Mutation::Group(GroupKey(owner.scope, key), attributes)],
    );
    ensure!(store.apply(actor, &wrong_kind).await == Err(Reason::Conflict));
    let untouched: bool = sqlx::query_scalar(
        "SELECT source_cursor = 0 AND directory_revision = 0 AND NOT pending_gap
            AND NOT EXISTS (SELECT 1 FROM work_connect_receipts WHERE organization_id = $1)
            AND NOT EXISTS (SELECT 1 FROM work_connect_resources WHERE organization_id IN ($1,$2))
            AND NOT EXISTS (SELECT 1 FROM work_connect_scim_owners WHERE organization_id = $1)
         FROM work_connect_provisioning_heads WHERE organization_id = $1",
    )
    .bind(foreign.scope.organization)
    .bind(owner.scope.organization)
    .fetch_one(pool)
    .await?;
    ensure!(untouched);
    ensure!(store.apply(actor, &held).await == pending);
    ensure!(store
        .apply(actor, &scim_change(owner, 1, vec![create]))
        .await
        .is_ok());
    let id: Uuid = sqlx::query_scalar(
        "SELECT resource_id FROM work_connect_resources WHERE scim_id = 'reserved'",
    )
    .fetch_one(pool)
    .await?;
    let off = scim_change(owner, 2, vec![Mutation::Status(user, false)]);
    ensure!(store.apply(actor, &off).await.is_ok());
    let drained = store.drain_next(actor).await;
    ensure!(
        matches!(drained, Ok(Some(r)) if matches!(r.outcome, Outcome::Published(report)
        if report.revision == DirectoryRevision(3) && report.counts.groups == 1))
    );
    let stable: bool = sqlx::query_scalar(
        "SELECT resource_id = $1 AND is_person AND block IS NOT NULL
            AND EXISTS (SELECT 1 FROM work_connect_resources
                        WHERE scim_id = 'drain-only' AND NOT is_person AND organization_id = $2)
         FROM work_connect_resources
         WHERE scim_id = 'reserved' AND organization_id = $2",
    )
    .bind(id)
    .bind(owner.scope.organization)
    .fetch_one(pool)
    .await?;
    ensure!(stable);
    Ok(())
}

async fn scim_retries(store: &Store, pool: &PgPool, principal: AdminPrincipal) -> Result<()> {
    let binding = scim_binding(store, pool, principal).await?;
    let authority = Authority::Workload(binding);
    let user = PersonKey(
        binding.scope,
        Key::Scim(ScimId::new("provider-user").ok_or_else(|| anyhow!("user"))?),
    );
    let group = GroupKey(
        binding.scope,
        Key::Scim(ScimId::new("provider-group").ok_or_else(|| anyhow!("group"))?),
    );
    let attributes = Attributes::new(b"shared").ok_or_else(|| anyhow!("profile"))?;
    let edge = Edge(group.clone(), user.clone());
    let create = Input::Delta(Delta {
        envelope: envelope(binding, 1),
        predecessor: Some(Position(0)),
        changes: vec![
            Mutation::Person(
                user.clone(),
                Entry {
                    attributes: attributes.clone(),
                    active: Some(true),
                },
            ),
            Mutation::Group(group, attributes),
            Mutation::Add(edge.clone()),
        ],
    });
    let (a, b) = tokio::join!(
        store.apply(authority, &create),
        store.apply(authority, &create)
    );
    ensure!(
        a == b
            && matches!(a, Ok(Committed::Source(r)) if matches!(r.outcome, Outcome::Published(report) if report.counts.edges == 1))
    );
    let mut patch = Delta {
        envelope: envelope(binding, 2),
        predecessor: Some(Position(1)),
        changes: vec![Mutation::Remove(edge), Mutation::Unresolved(Issue::Nested)],
    };
    ensure!(
        store.apply(authority, &Input::Delta(patch.clone())).await
            == Err(Reason::Invalid(Issue::Nested))
    );
    patch.changes.truncate(1);
    patch.changes.push(Mutation::Status(user, false));
    let updated = store.apply(authority, &Input::Delta(patch)).await;
    ensure!(
        matches!(updated, Ok(Committed::Source(r)) if matches!(r.outcome, Outcome::Published(report)
        if report.counts.edges == 1 && report.counts.withdrawals == 1))
    );
    let allocated: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT resource_id) FROM work_connect_resources WHERE organization_id = $1",
    )
    .bind(binding.scope.organization)
    .fetch_one(pool)
    .await?;
    ensure!(allocated == 2);
    Ok(())
}

async fn initial_cut(store: &Store, binding: Binding) -> Result<()> {
    let authority = Authority::Workload(binding);
    let mut cut = Cut {
        envelope: envelope(binding, 1),
        base: Position(0),
        run: Uuid::new_v4(),
        snapshot: Snapshot::default(),
    };
    let partial = Coverage::Incomplete(Issue::Interrupted);
    ensure!(store.stage(authority, &cut, partial).await == Ok(()));
    ensure!(
        store.apply(authority, &Input::FinishCut(cut.clone())).await
            == Err(Reason::Incomplete(Issue::Interrupted))
    );
    cut.snapshot.people.insert(
        person(binding),
        Entry {
            attributes: Attributes::new(b"first").ok_or_else(|| anyhow!("profile"))?,
            active: Some(true),
        },
    );
    ensure!(store.stage(authority, &cut, partial).await == Err(Reason::Conflict));
    ensure!(store.stage(authority, &cut, Coverage::Complete).await == Ok(()));
    let mut tampered = cut.clone();
    tampered.snapshot.people.clear();
    ensure!(store.apply(authority, &Input::FinishCut(tampered)).await == Err(Reason::Conflict));
    let input = Input::FinishCut(cut);
    let first = store.apply(authority, &input).await;
    ensure!(
        matches!(first, Ok(Committed::Source(r)) if matches!(r.outcome, Outcome::Published(report) if report.unresolved == 1))
    );
    ensure!(store.apply(authority, &input).await == first);
    Ok(())
}

async fn recovery(store: &Store, pool: &PgPool, admin: Admin, binding: Binding) -> Result<()> {
    let authority = Authority::Administrator(admin);
    let control = Control {
        id: Uuid::new_v4(),
        admin,
    };
    let mut proof = Recovery {
        person: person(binding),
        withdrawal: DirectoryRevision(2),
        active: Observation {
            binding,
            position: Position(3),
        },
    };
    let input = Input::ApproveRecovery(control, proof.clone());
    ensure!(store.apply(authority, &input).await == Err(Reason::Denied));
    seed_control_fences(pool, admin).await?;
    proof.active.position = Position(2);
    ensure!(
        store
            .apply(authority, &Input::ApproveRecovery(control, proof))
            .await
            == Err(Reason::Stale)
    );
    let result = store.apply(authority, &input).await;
    ensure!(
        matches!(result, Ok(Committed::Control(report)) if report.revision == DirectoryRevision(4))
    );
    ensure!(store.apply(authority, &input).await == result);
    let unassociated: bool = sqlx::query_scalar(
        "SELECT NOT confirmed AND target_reference IS NULL AND association_revision IS NULL
         FROM work_connect_resources WHERE organization_id = $1 AND is_person",
    )
    .bind(admin.organization)
    .fetch_one(pool)
    .await?;
    ensure!(unassociated);
    check_state(pool, 3, 4, false).await
}

async fn empty_review(
    store: &Store,
    peer: &Store,
    pool: &PgPool,
    admin: Admin,
    binding: Binding,
) -> Result<()> {
    let authority = Authority::Workload(binding);
    let cut = Cut {
        envelope: envelope(binding, 4),
        base: Position(3),
        run: Uuid::new_v4(),
        snapshot: Snapshot::default(),
    };
    ensure!(store.stage(authority, &cut, Coverage::Complete).await == Ok(()));
    let Ok(Committed::Source(receipt)) =
        store.apply(authority, &Input::FinishCut(cut.clone())).await
    else {
        return Err(anyhow!("expected pending review"));
    };
    ensure!(receipt.outcome == Outcome::PendingReview(DirectoryRevision(4)));
    check_state(pool, 3, 4, false).await?;
    let control = Control {
        id: Uuid::new_v4(),
        admin,
    };
    let review = Review {
        digest: receipt.digest,
        revision: DirectoryRevision(4),
    };
    let input = Input::ConfirmCut(control, review, cut.clone());
    ensure!(store.apply(authority, &input).await == Err(Reason::Denied));
    let actor = Authority::Administrator(admin);
    sqlx::query(
        "ALTER TABLE work_connect_publication_intents ADD CONSTRAINT fixture_reject
                 CHECK (revision <> 5)",
    )
    .execute(pool)
    .await?;
    ensure!(store.apply(actor, &input).await == Err(Reason::Unavailable));
    check_state(pool, 3, 4, false).await?;
    sqlx::query("ALTER TABLE work_connect_publication_intents DROP CONSTRAINT fixture_reject")
        .execute(pool)
        .await?;
    notifications::check_insert_rollback(store, pool, actor, &input, control.id).await?;
    let result = store.apply(actor, &input).await;
    let Ok(Committed::Control(report)) = result else {
        return Err(anyhow!("expected the exact confirmed publication"));
    };
    ensure!(report.counts.withdrawals == 1);
    let event_id = notifications::pending_revision(pool, binding, report).await?;
    ensure!(store.apply(actor, &input).await == result);
    let mut alias = cut;
    alias.envelope.operation = Uuid::new_v4();
    ensure!(matches!(
        store.apply(authority, &Input::FinishCut(alias)).await,
        Ok(Committed::Source(r))
            if r.envelope == receipt.envelope
                && matches!(r.outcome, Outcome::Published(report) if result == Ok(Committed::Control(report)))
    ));
    notifications::check_revoked_confirmation(store, pool, admin, &input).await?;
    ensure!(notifications::pending_revision(pool, binding, report).await? == event_id);
    notifications::check_dispatch(store, peer, pool, event_id).await?;
    check_state(pool, 4, 5, true).await
}

async fn seed_control_fences(pool: &PgPool, admin: Admin) -> Result<()> {
    sqlx::query(
        "INSERT INTO work_connect_control_authority (organization_id, principal, fence, action)
                 VALUES ($1, $2, $3, 'recover'), ($1, $2, $3, 'confirm')",
    )
    .bind(admin.organization)
    .bind(admin.principal.as_bytes())
    .bind(i64::try_from(admin.fence)?)
    .execute(pool)
    .await?;
    Ok(())
}

async fn check_state(pool: &PgPool, cursor: i64, revision: i64, blocked: bool) -> Result<()> {
    let row: (i64, i64, bool, i64) = sqlx::query_as(
        "SELECT source_cursor, directory_revision,
                (SELECT block IS NOT NULL FROM work_connect_resources WHERE is_person),
                (SELECT count(*) FROM work_connect_publication_intents)
         FROM work_connect_provisioning_heads",
    )
    .fetch_one(pool)
    .await?;
    ensure!(row == (cursor, revision, blocked, revision));
    Ok(())
}
