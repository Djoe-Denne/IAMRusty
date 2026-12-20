use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use super::{
    claim, decide, Activity, Admin, Attributes, Authority, Binding, Cause, Claim, ConfigRevision,
    Control, Coverage, Cut, Decision, Delta, DirectoryRevision, Edge, Entry, Envelope, Epoch,
    Facts, GroupKey, Head, Input, Issue, Key, Lookup, Mutation, Observation, Order, Outcome,
    Overlap, PersonKey, Position, Publication, Reason, Receipt, Recovery, ResourceOwner, Review,
    ScimId, Scope, Selection, Snapshot, SourceKind, Stage, TargetEvidence, MAX_CHANGES,
    MAX_PENDING,
};

const fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

const fn binding() -> Binding {
    Binding {
        scope: Scope {
            organization: id(1),
            population: id(2),
            source: id(3),
        },
        kind: SourceKind::Scim,
        fingerprint: [4; 32],
        epoch: Epoch(5),
        config: ConfigRevision(7),
        enabled: true,
    }
}

#[test]
fn sealed_export_matches_both_independent_campaign_manifests() {
    use std::fmt::Write as _;
    let binding = Binding {
        kind: SourceKind::Ldap,
        epoch: Epoch(1),
        config: ConfigRevision(1),
        ..binding()
    };
    let person = PersonKey(binding.scope, Key::Ldap(id(7)));
    let group = GroupKey(binding.scope, Key::Ldap(id(8)));
    for (position, name, active, expected) in [
        (
            1,
            "Alex",
            true,
            "6738b87515e82f337d3128f58e1b614bf4b088e5246e7a5c1de1e3248454497e",
        ),
        (
            2,
            "Alex Renamed",
            false,
            "eef58283c80b0b3d8b594d93b4dce22774330cbb439d269c7368d3c7b87f8074",
        ),
    ] {
        let entry = Entry {
            attributes: Attributes::new(name.as_bytes()).unwrap(),
            active: Some(active),
        };
        let data = Snapshot {
            people: BTreeMap::from([(person.clone(), entry)]),
            groups: BTreeMap::from([(group.clone(), Attributes::new(b"Research").unwrap())]),
            edges: BTreeSet::from([Edge(group.clone(), person.clone())]),
        };
        let mut actual = String::new();
        for byte in super::export_fingerprint(binding, Position(position), &data) {
            write!(actual, "{byte:02x}").unwrap();
        }
        assert_eq!(actual, expected);
    }
}

fn admin() -> Admin {
    Admin {
        organization: id(1),
        principal: super::AdminPrincipal::from_verified("https://platform.example", id(9)).unwrap(),
        fence: 8,
    }
}

fn control(n: u128) -> Control {
    Control {
        id: id(n),
        admin: admin(),
    }
}

fn facts() -> Facts {
    let head = Head {
        binding: binding(),
        cursor: Position(40),
        revision: DirectoryRevision(12),
        needs_cut: false,
    };
    Facts::new(head, Authority::Workload(head.binding))
}

fn person(n: u128) -> PersonKey {
    PersonKey(binding().scope, Key::Scim(scim(n)))
}

fn scim(n: u128) -> ScimId {
    ScimId::new(&format!("resource-{n}")).unwrap()
}

fn group() -> GroupKey {
    GroupKey(binding().scope, Key::Scim(scim(90)))
}

fn edge() -> Edge {
    Edge(group(), person(1))
}

fn attrs(name: &str) -> Attributes {
    Attributes::new(name.as_bytes()).unwrap()
}

fn entry(active: Option<bool>) -> Entry {
    Entry {
        attributes: attrs("shared@example.org"),
        active,
    }
}

fn upsert(n: u128, active: Option<bool>) -> Mutation {
    Mutation::Person(person(n), entry(active))
}

fn delta(position: u64, changes: Vec<Mutation>) -> Delta {
    Delta {
        envelope: Envelope {
            binding: binding(),
            operation: id(u128::from(position)),
            position: Position(position),
        },
        predecessor: Some(Position(position - 1)),
        changes,
    }
}

fn publish(f: &mut Facts, input: &Input) -> Box<Publication> {
    let Decision::Publish(plan) = decide(f, input) else {
        panic!("expected an atomic publication");
    };
    assert_eq!(plan.expected, f.head);
    assert_eq!(plan.next.revision.0, f.head.revision.0 + 1);
    assert_eq!(plan.intent(), (f.head.binding.scope, plan.next.revision));
    f.head = plan.next;
    f.directory.clone_from(&plan.directory);
    f.blocks.extend(plan.withdrawals.clone());
    if let Some(person) = &plan.lift {
        f.blocks.remove(person);
    }
    f.lookup = Lookup::default();
    plan
}

fn apply(f: &mut Facts, position: u64, changes: Vec<Mutation>) -> Box<Publication> {
    publish(f, &Input::Delta(delta(position, changes)))
}

fn held(f: &Facts, input: &Input) -> Receipt {
    let Decision::Hold(receipt) = decide(f, input) else {
        panic!("expected durable hold without publication");
    };
    receipt
}

fn refuses(f: &Facts, input: &Input, expected: Reason) {
    assert_eq!(decide(f, input), Decision::Rejected(expected));
}

#[test]
fn administrator_fence_requires_both_issuer_and_subject() {
    let principal = super::AdminPrincipal::from_verified;
    let actor = admin().principal;
    assert_eq!(principal("https://platform.example", id(9)), Some(actor));
    assert_ne!(principal("https://other.example", id(9)), Some(actor));
    assert_ne!(principal("https://platform.example", id(10)), Some(actor));
    assert_eq!(principal("", id(9)), None);
    assert_eq!(principal("https://platform.example", Uuid::nil()), None);
}

#[test]
fn first_claim_is_organization_scoped_and_a_second_source_cannot_replace_the_winner() {
    let mut selection = Selection {
        organization: id(1),
        config: ConfigRevision(7),
        current: None,
        administrator: None,
        overlap: Overlap::None,
        pending_gap: false,
    };
    let mut request = Claim {
        admin: admin(),
        expected: ConfigRevision(7),
        reviewed: None,
        scope: binding().scope,
        kind: SourceKind::Scim,
        fingerprint: [4; 32],
    };
    assert_eq!(claim(&selection, request), Err(Reason::Denied));
    selection.administrator = Some(admin());
    let winner = claim(&selection, request).unwrap();
    assert_eq!(winner.binding.config, ConfigRevision(8));
    selection.config = winner.binding.config;
    selection.current = Some(winner);
    request.scope.source = id(100);
    request.kind = SourceKind::Ldap;
    assert_eq!(claim(&selection, request), Err(Reason::Conflict));
    request.expected = selection.config;
    request.scope.population = id(22);
    selection.current = None;
    selection.overlap = Overlap::Unproven;
    assert_eq!(claim(&selection, request), Err(Reason::Conflict));
}

#[test]
fn claims_compare_the_winner_and_require_disjointness_and_reviewed_cutover() {
    let current = facts().head;
    let mut selection = Selection {
        organization: id(1),
        config: ConfigRevision(7),
        current: Some(current),
        administrator: Some(admin()),
        overlap: Overlap::Unproven,
        pending_gap: false,
    };
    let mut change = Claim {
        admin: admin(),
        expected: ConfigRevision(7),
        reviewed: Some(current.binding),
        scope: Scope {
            source: id(6),
            ..binding().scope
        },
        kind: SourceKind::Ldap,
        fingerprint: [8; 32],
    };
    assert_eq!(claim(&selection, change), Err(Reason::Conflict));
    selection.overlap = Overlap::Disjoint;
    selection.pending_gap = true;
    assert_eq!(claim(&selection, change), Err(Reason::Conflict));
    selection.pending_gap = false;
    change.reviewed = None;
    assert_eq!(claim(&selection, change), Err(Reason::Conflict));
    change.reviewed = Some(current.binding);
    let winner = claim(&selection, change).unwrap();
    assert!(winner.needs_cut);
    assert_eq!(winner.binding.epoch, Epoch(6));
    assert_eq!(winner.revision, current.revision);
    assert_eq!(winner.cursor, Position(0));
    selection.current = Some(winner);
    selection.config = winner.binding.config;
    let narrowed = Claim {
        reviewed: Some(winner.binding),
        expected: winner.binding.config,
        fingerprint: [9; 32],
        ..change
    };
    assert_eq!(claim(&selection, narrowed), Err(Reason::Conflict));
    change.kind = SourceKind::Scim;
    assert_eq!(claim(&selection, change), Err(Reason::Conflict));
    let f = Facts::new(winner, Authority::Workload(current.binding));
    refuses(
        &f,
        &Input::Delta(delta(41, vec![upsert(1, None)])),
        Reason::Stale,
    );
}

#[test]
fn equal_attributes_create_distinct_keys_rename_keeps_edges_and_replacement_inherits_nothing() {
    let mut f = facts();
    let created = apply(
        &mut f,
        41,
        vec![
            upsert(1, Some(true)),
            upsert(2, Some(true)),
            Mutation::Group(group(), attrs("sales")),
            Mutation::Add(edge()),
        ],
    );
    assert_eq!(created.report.unresolved, 2);
    assert_eq!(created.report.counts.people, 2);
    assert_eq!(created.report.counts.edges, 1);
    assert_eq!(f.directory.people.len(), 2);
    let active = f.directory.people[&person(1)].activity;
    apply(
        &mut f,
        42,
        vec![
            Mutation::Person(
                person(1),
                Entry {
                    attributes: attrs("renamed"),
                    active: None,
                },
            ),
            Mutation::Group(group(), attrs("new label")),
        ],
    );
    assert_eq!(f.directory.edges, BTreeSet::from([edge()]));
    assert_eq!(f.directory.people[&person(1)].activity, active);
    assert_eq!(f.directory.groups[&group()], attrs("new label"));
    apply(
        &mut f,
        43,
        vec![Mutation::DeletePerson(person(1)), upsert(3, None)],
    );
    assert!(f.directory.edges.is_empty());
    assert_eq!(f.directory.people[&person(3)].activity, Activity::Unknown);
    assert_eq!(f.blocks[&person(1)].cause, Cause::Deleted);
    assert!(!f.blocks.contains_key(&person(3)));
}

#[test]
fn edge_and_group_loss_are_not_person_withdrawals() {
    let mut f = facts();
    apply(
        &mut f,
        41,
        vec![
            upsert(1, Some(true)),
            Mutation::Group(group(), attrs("sales")),
            Mutation::Add(edge()),
        ],
    );
    apply(&mut f, 42, vec![Mutation::Remove(edge())]);
    assert!(f.directory.edges.is_empty());
    apply(
        &mut f,
        43,
        vec![Mutation::Add(edge()), Mutation::DeleteGroup(group())],
    );
    assert!(f.directory.edges.is_empty());
    assert!(f.blocks.is_empty());
    assert!(matches!(
        f.directory.people[&person(1)].activity,
        Activity::Active(_)
    ));
}

#[test]
fn invalid_last_operation_fails_the_whole_patch_and_foreign_keys_never_resolve() {
    let mut f = facts();
    let mut foreign = person(1);
    foreign.0.organization = id(100);
    let gap = delta(42, vec![Mutation::Add(Edge(group(), foreign.clone()))]);
    refuses(&f, &Input::Delta(gap), Reason::Conflict);
    for (mutation, reason) in [
        (Mutation::Add(Edge(group(), foreign)), Reason::Conflict),
        (Mutation::Add(edge()), Reason::Invalid(Issue::Missing)),
        (
            Mutation::Unresolved(Issue::Nested),
            Reason::Invalid(Issue::Nested),
        ),
        (
            Mutation::Unresolved(Issue::Ambiguous),
            Reason::Invalid(Issue::Ambiguous),
        ),
        (
            Mutation::Group(
                GroupKey(binding().scope, Key::Scim(scim(1))),
                attrs("group"),
            ),
            Reason::Conflict,
        ),
    ] {
        refuses(
            &f,
            &Input::Delta(delta(41, vec![upsert(1, None), mutation])),
            reason,
        );
    }
    f.registered
        .insert(scim(1), ResourceOwner::Group(binding().scope));
    refuses(
        &f,
        &Input::Delta(delta(41, vec![upsert(1, None)])),
        Reason::Conflict,
    );
    assert!(f.directory.people.is_empty());
}

#[test]
fn admission_precedes_receipts_and_same_position_retry_preserves_original_operation() {
    let mut f = facts();
    let mut request = delta(41, vec![upsert(1, None), Mutation::Status(person(1), true)]);
    let receipt = publish(&mut f, &Input::Delta(request.clone()))
        .source
        .unwrap();
    f.lookup.position = Some(receipt);
    request.envelope.operation = id(99);
    let retry = Input::Delta(request.clone());
    assert_eq!(
        decide(&f, &retry),
        Decision::Replay {
            receipt,
            alias: id(99)
        }
    );
    let mut other = binding();
    other.scope.organization = id(2);
    f.authority = Authority::Workload(other);
    refuses(&f, &retry, Reason::Denied);
    f.authority = Authority::Denied;
    refuses(&f, &retry, Reason::Denied);
    f.authority = Authority::Workload(binding());
    f.head.binding.enabled = false;
    refuses(&f, &retry, Reason::Denied);
    f.head.binding.enabled = true;
    request.changes.reverse();
    refuses(&f, &Input::Delta(request.clone()), Reason::Conflict);
    request.changes.reverse();
    request.predecessor = Some(Position(39));
    refuses(&f, &Input::Delta(request), Reason::Conflict);
    f.lookup.operation = f.lookup.position.take();
    let mut reused = delta(42, vec![upsert(1, None)]);
    reused.envelope.operation = id(41);
    refuses(&f, &Input::Delta(reused), Reason::Conflict);
}

#[test]
fn gap_requires_ordered_drain_after_restart_and_never_undoes_withdrawal() {
    let mut f = facts();
    let active = delta(42, vec![upsert(1, Some(true))]);
    let wait = held(&f, &Input::Delta(active.clone()));
    assert_eq!(wait.outcome, Outcome::PendingGap);
    assert_eq!(f.head.cursor, Position(40));
    f.pending.insert(Position(41), Position(42));
    let withdrawn = apply(&mut f, 41, vec![upsert(1, Some(false))])
        .source
        .unwrap();
    f.lookup.position = Some(wait);
    assert!(matches!(
        decide(&f, &Input::Delta(active.clone())),
        Decision::Replay { .. }
    ));
    let plan = publish(&mut f, &Input::Drain(active.clone()));
    let published = Receipt {
        outcome: Outcome::Published(plan.report),
        ..wait
    };
    assert_eq!(plan.source, Some(published));
    f.pending.clear();
    f.lookup.position = Some(published);
    assert_eq!(
        decide(&f, &Input::Delta(active.clone())),
        Decision::Replay {
            receipt: published,
            alias: id(42),
        }
    );
    let mut ordered = facts();
    apply(&mut ordered, 41, vec![upsert(1, Some(false))]);
    publish(&mut ordered, &Input::Delta(active));
    assert_eq!(f.head, ordered.head);
    assert_eq!(f.directory, ordered.directory);
    assert_eq!(f.blocks, ordered.blocks);
    assert_eq!(f.blocks[&person(1)].cause, Cause::Deactivated);
    f.lookup.position = Some(withdrawn);
    let replay = Input::Delta(delta(41, vec![upsert(1, Some(false))]));
    assert_eq!(
        decide(&f, &replay),
        Decision::Replay {
            receipt: withdrawn,
            alias: id(41)
        }
    );
    refuses(
        &f,
        &Input::Delta(delta(41, vec![upsert(1, Some(true))])),
        Reason::Conflict,
    );
    f.lookup = Lookup::default();
    refuses(
        &f,
        &Input::Delta(delta(39, vec![upsert(1, Some(true))])),
        Reason::Stale,
    );
}

#[test]
fn deferred_edge_resolves_only_against_its_predecessor_and_forks_cannot_jump_it() {
    let mut f = facts();
    let change = delta(42, vec![Mutation::Add(edge())]);
    let wait = held(&f, &Input::Delta(change.clone()));
    f.pending.insert(Position(41), Position(42));
    let mut jump = delta(43, vec![upsert(1, Some(true))]);
    for predecessor in [
        None,
        Some(Position(40)),
        Some(Position(41)),
        Some(Position(43)),
    ] {
        jump.predecessor = predecessor;
        refuses(&f, &Input::Delta(jump.clone()), Reason::Conflict);
    }
    apply(
        &mut f,
        41,
        vec![upsert(1, None), Mutation::Group(group(), attrs("G"))],
    );
    f.lookup.position = Some(wait);
    publish(&mut f, &Input::Drain(change));
    assert!(f.directory.edges.contains(&edge()));
}

#[test]
fn capacity_exhaustion_does_not_acknowledge_unstored_work_or_wrap_revisions() {
    let mut f = facts();
    for n in 0..MAX_PENDING {
        let start = 100 + u64::try_from(n).unwrap();
        f.pending.insert(Position(start), Position(start + 1));
    }
    refuses(
        &f,
        &Input::Delta(delta(42, vec![upsert(1, None)])),
        Reason::Unavailable,
    );
    refuses(
        &f,
        &Input::Delta(delta(41, vec![upsert(1, None); MAX_CHANGES + 1])),
        Reason::Unavailable,
    );
    f.head.revision = DirectoryRevision(u64::MAX);
    refuses(
        &f,
        &Input::Delta(delta(41, vec![upsert(1, None)])),
        Reason::Unavailable,
    );
    assert!(ScimId::new("").is_none());
    assert!(ScimId::new(&"a".repeat(4097)).is_none());
    assert!(Attributes::new(&[0; 8192]).is_none());
}

fn scan(f: &mut Facts, position: u64, count: u128) -> Cut {
    let envelope = Envelope {
        binding: f.head.binding,
        operation: id(u128::from(position)),
        position: Position(position),
    };
    let run = id(1000 + u128::from(position));
    let people = (1..=count).map(|n| {
        let key = match envelope.binding.kind {
            SourceKind::Ldap => Key::Ldap(id(n)),
            SourceKind::Ad => Key::Ad(id(n)),
            SourceKind::Scim => Key::Scim(scim(n)),
        };
        (PersonKey(envelope.binding.scope, key), entry(Some(true)))
    });
    let cut = Cut {
        envelope,
        run,
        base: f.head.cursor,
        snapshot: Snapshot {
            people: people.collect(),
            groups: BTreeMap::new(),
            edges: BTreeSet::new(),
        },
    };
    f.stage = Some(Stage::from_cut(&cut, Coverage::Complete));
    cut
}

#[test]
fn interrupted_scan_retains_twenty_then_verified_resume_proves_exactly_one_absence() {
    for kind in [SourceKind::Ldap, SourceKind::Ad] {
        let mut f = facts();
        f.head.binding.kind = kind;
        f.authority = Authority::Workload(f.head.binding);
        let full = scan(&mut f, 41, 20);
        publish(&mut f, &Input::FinishCut(full));
        let partial = scan(&mut f, 42, 2);
        let stage = f.stage.as_mut().unwrap();
        stage.coverage = Coverage::Incomplete(Issue::Interrupted);
        refuses(
            &f,
            &Input::FinishCut(partial),
            Reason::Incomplete(Issue::Interrupted),
        );
        assert_eq!(f.directory.people.len(), 20);
        assert_eq!(f.head.cursor, Position(41));
        let resumed = scan(&mut f, 42, 19);
        let mut substituted = resumed.clone();
        substituted.snapshot.people.pop_last();
        refuses(
            &f,
            &Input::FinishCut(substituted),
            Reason::Incomplete(Issue::Proof),
        );
        assert_eq!(f.head.cursor, Position(41));
        assert_eq!(f.directory.people.len(), 20);
        assert!(f.blocks.is_empty());
        let plan = publish(&mut f, &Input::FinishCut(resumed));
        assert_eq!(f.directory.people.len(), 19);
        assert_eq!(plan.withdrawals.len(), 1);
        let last = if kind == SourceKind::Ldap {
            Key::Ldap(id(20))
        } else {
            Key::Ad(id(20))
        };
        assert_eq!(
            f.blocks[&PersonKey(binding().scope, last)].cause,
            Cause::Absent
        );
        assert_eq!(f.head.cursor, Position(42));
    }
}

#[test]
fn no_partial_empty_mismatched_run_invalid_edge_or_positive_cut_over_a_gap() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    let mut cut = scan(&mut f, 45, 0);
    for issue in [
        Issue::Interrupted,
        Issue::Visibility,
        Issue::Pages,
        Issue::Ambiguous,
    ] {
        f.stage.as_mut().unwrap().coverage = Coverage::Incomplete(issue);
        refuses(
            &f,
            &Input::FinishCut(cut.clone()),
            Reason::Incomplete(issue),
        );
    }
    f.stage.as_mut().unwrap().coverage = Coverage::Complete;
    cut.run = id(9);
    refuses(&f, &Input::FinishCut(cut), Reason::Incomplete(Issue::Proof));
    let mut cut = scan(&mut f, 45, 1);
    cut.snapshot.edges.insert(edge());
    f.stage = Some(Stage::from_cut(&cut, Coverage::Complete));
    refuses(
        &f,
        &Input::FinishCut(cut.clone()),
        Reason::Incomplete(Issue::Missing),
    );
    cut.snapshot.edges.clear();
    f.stage = Some(Stage::from_cut(&cut, Coverage::Complete));
    f.pending.insert(Position(43), Position(44));
    refuses(&f, &Input::FinishCut(cut), Reason::Conflict);
}

fn review(f: &mut Facts) -> (Cut, Review) {
    let cut = scan(f, 50, 0);
    let receipt = held(f, &Input::FinishCut(cut.clone()));
    assert_eq!(receipt.outcome, Outcome::PendingReview(f.head.revision));
    f.lookup.review_position = Some(receipt);
    f.authority = Authority::Administrator(admin());
    let review = Review {
        digest: receipt.digest,
        revision: f.head.revision,
    };
    (cut, review)
}

#[test]
fn draining_requires_the_predecessor_interval_and_original_receipt() {
    let mut f = facts();
    let next = delta(42, vec![upsert(1, Some(true))]);
    let receipt = held(&f, &Input::Delta(next.clone()));
    let drain = Input::Drain(next);
    f.pending.insert(Position(41), Position(42));
    f.lookup.position = Some(receipt);
    refuses(&f, &drain, Reason::Conflict);
    f.head.cursor = Position(41);
    f.lookup = Lookup::default();
    refuses(&f, &drain, Reason::Conflict);
    f.lookup.position = Some(receipt);
    f.pending.clear();
    refuses(&f, &drain, Reason::Conflict);
}

#[test]
fn complete_cut_publishes_the_group_and_its_direct_edge_together() {
    let mut f = facts();
    let mut cut = scan(&mut f, 41, 1);
    cut.snapshot.groups.insert(group(), attrs("G"));
    cut.snapshot.edges.insert(edge());
    f.stage = Some(Stage::from_cut(&cut, Coverage::Complete));
    publish(&mut f, &Input::FinishCut(cut));
    assert_eq!(f.directory.groups, BTreeMap::from([(group(), attrs("G"))]));
    assert_eq!(f.directory.edges, BTreeSet::from([edge()]));
}

#[test]
fn approval_cannot_bridge_an_ordered_gap() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    let (cut, review) = review(&mut f);
    let approval = f.lookup.review_position;
    f.authority = Authority::Workload(binding());
    f.lookup = Lookup::default();
    let next = delta(51, vec![upsert(1, Some(true))]);
    assert_eq!(held(&f, &Input::Delta(next)).outcome, Outcome::PendingGap);
    f.authority = Authority::Administrator(admin());
    f.lookup.review_position = approval;
    let confirm = Input::ConfirmCut(control(800), review, cut);
    f.pending.insert(Position(49), Position(51));
    refuses(&f, &confirm, Reason::Conflict);
    f.pending.remove(&Position(49));
    f.pending.insert(Position(50), Position(51));
    refuses(&f, &confirm, Reason::Conflict);
    assert_eq!(f.head.cursor, Position(41));
    assert!(f.blocks.is_empty());
}

#[test]
fn active_only_cut_cannot_hide_a_withdrawal_in_a_gap() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    let next = delta(44, vec![upsert(2, Some(true))]);
    let waiting = held(&f, &Input::Delta(next.clone()));
    f.pending.insert(Position(43), Position(44));
    let cut = scan(&mut f, 43, 1);
    refuses(&f, &Input::FinishCut(cut), Reason::Conflict);

    let deactivation = apply(&mut f, 42, vec![Mutation::Status(person(1), false)]);
    let block = f.blocks[&person(1)];
    assert_eq!(deactivation.withdrawals.len(), 1);
    assert_eq!(block.cause, Cause::Deactivated);
    assert_eq!(block.observed.position, Position(42));

    let active = apply(&mut f, 43, vec![Mutation::Status(person(1), true)]);
    assert!(active.withdrawals.is_empty());
    assert!(active.lift.is_none());
    assert_eq!(
        f.directory.people[&person(1)].activity,
        Activity::Active(Observation {
            binding: f.head.binding,
            position: Position(43),
        })
    );
    assert_eq!(f.blocks[&person(1)], block);
    f.lookup.position = Some(waiting);
    let drained = publish(&mut f, &Input::Drain(next));
    assert_eq!(
        drained.source,
        Some(Receipt {
            outcome: Outcome::Published(drained.report),
            ..waiting
        })
    );
    assert_eq!(f.head.cursor, Position(44));
    assert_eq!(f.blocks[&person(1)], block);
}

#[test]
fn reviewed_empty_cut_requires_exact_content_and_current_permission_and_commits_once() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(false))]);
    let (cut, review) = review(&mut f);
    assert_eq!(f.head.cursor, Position(41));
    let confirm = Input::ConfirmCut(control(800), review, cut.clone());
    f.authority = Authority::Administrator(Admin {
        fence: 9,
        ..admin()
    });
    refuses(&f, &confirm, Reason::Denied);
    f.authority = Authority::Administrator(admin());
    let mut wrong = review;
    wrong.digest[0] ^= 1;
    refuses(
        &f,
        &Input::ConfirmCut(control(800), wrong, cut.clone()),
        Reason::Conflict,
    );
    let mut stale = review;
    stale.revision.0 -= 1;
    refuses(
        &f,
        &Input::ConfirmCut(control(800), stale, cut.clone()),
        Reason::Stale,
    );
    let mut changed = cut;
    changed.snapshot.groups.insert(group(), attrs("G"));
    refuses(
        &f,
        &Input::ConfirmCut(control(800), review, changed),
        Reason::Conflict,
    );
    f.stage.as_mut().unwrap().coverage = Coverage::Incomplete(Issue::Pages);
    refuses(&f, &confirm, Reason::Incomplete(Issue::Pages));
    f.stage.as_mut().unwrap().coverage = Coverage::Complete;
    let plan = publish(&mut f, &confirm);
    assert_eq!(f.head.cursor, Position(50));
    assert!(f.directory.people.is_empty());
    assert_eq!(f.blocks[&person(1)].cause, Cause::Absent);
    f.lookup.control = plan.control;
    f.stage = None;
    assert_eq!(decide(&f, &confirm), Decision::ControlReplay(plan.report));
    let Input::ConfirmCut(action, review, mut cut) = confirm else {
        unreachable!();
    };
    let different = delta(51, vec![upsert(2, Some(true))]);
    cut.envelope.operation = different.envelope.operation;
    f.lookup.operation = Some(Receipt {
        envelope: different.envelope,
        order: Order::After(Position(50)),
        digest: [0; 32],
        outcome: Outcome::Published(plan.report),
    });
    refuses(
        &f,
        &Input::ConfirmCut(action, review, cut),
        Reason::Conflict,
    );
}

#[test]
fn pending_review_does_not_delay_last_deactivation_and_cannot_override_it() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    let (cut, review) = review(&mut f);
    let receipt = f.lookup.review_position.take();
    f.authority = Authority::Workload(binding());
    apply(&mut f, 42, vec![Mutation::Status(person(1), false)]);
    refuses(&f, &Input::FinishCut(cut.clone()), Reason::Stale);
    f.lookup.review_position = receipt;
    f.authority = Authority::Administrator(admin());
    refuses(
        &f,
        &Input::ConfirmCut(control(10), review, cut),
        Reason::Stale,
    );
    assert_eq!(f.head.cursor, Position(42));
    assert_eq!(f.blocks[&person(1)].cause, Cause::Deactivated);
}

#[test]
fn empty_review_cannot_reserve_the_position_of_an_explicit_deactivation() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    let (cut, review) = review(&mut f);
    let prior_review = f.lookup.review_position;
    f.authority = Authority::Workload(binding());
    let mut deactivation = delta(50, vec![Mutation::Status(person(1), false)]);
    deactivation.predecessor = Some(Position(41));
    deactivation.envelope.operation = id(502);
    let plan = publish(&mut f, &Input::Delta(deactivation));
    assert_eq!(plan.withdrawals.len(), 1);
    assert_eq!(f.head.cursor, Position(50));
    assert_eq!(f.blocks[&person(1)].cause, Cause::Deactivated);
    f.lookup.review_position = prior_review;
    f.authority = Authority::Administrator(admin());
    refuses(
        &f,
        &Input::ConfirmCut(control(10), review, cut),
        Reason::Stale,
    );
}

#[test]
fn early_explicit_deactivation_preserves_the_cutover_fence() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(true))]);
    f.head.binding.epoch = Epoch(6);
    f.head.needs_cut = true;
    f.head.cursor = Position(0);
    f.authority = Authority::Workload(f.head.binding);
    let (cut, review) = review(&mut f);
    let prior_review = f.lookup.review_position;

    f.authority = Authority::Workload(binding());
    let mut deactivation = delta(50, vec![Mutation::Status(person(1), false)]);
    deactivation.predecessor = Some(Position(0));
    refuses(&f, &Input::Delta(deactivation.clone()), Reason::Stale);
    deactivation.envelope.binding = f.head.binding;
    f.authority = Authority::Workload(f.head.binding);
    let plan = publish(&mut f, &Input::Delta(deactivation));
    assert_eq!(plan.withdrawals.len(), 1);
    assert_eq!(f.blocks[&person(1)].cause, Cause::Deactivated);
    assert!(f.head.needs_cut);
    f.lookup.review_position = prior_review;
    f.authority = Authority::Administrator(admin());
    refuses(
        &f,
        &Input::ConfirmCut(control(10), review, cut),
        Reason::Stale,
    );
}

fn approval(f: &Facts, position: u64) -> Recovery {
    Recovery {
        person: person(1),
        withdrawal: f.blocks[&person(1)].revision,
        active: Observation {
            binding: f.head.binding,
            position: Position(position),
        },
    }
}

#[test]
fn recovery_needs_exact_latest_active_and_withdrawal_and_never_replays_grants() {
    let mut f = facts();
    let target = TargetEvidence {
        reference: id(82),
        association_revision: 4,
    };
    f.prior_targets.insert(person(1), target);
    apply(&mut f, 41, vec![upsert(1, Some(false))]);
    assert_eq!(f.blocks[&person(1)].prior_target, Some(target));
    let recovery = approval(&f, 42);
    let approve = Input::ApproveRecovery(control(800), recovery.clone());
    f.authority = Authority::Administrator(admin());
    refuses(&f, &approve, Reason::Stale);
    f.authority = Authority::Workload(binding());
    apply(&mut f, 42, vec![upsert(1, Some(true))]);
    assert!(f.blocks.contains_key(&person(1)));
    refuses(&f, &approve, Reason::Denied);
    f.authority = Authority::Administrator(admin());
    let plan = publish(&mut f, &approve);
    assert_eq!(plan.lift, Some(person(1)));
    assert!(plan.source.is_none());
    assert_eq!(f.head.cursor, Position(42));
    f.authority = Authority::Workload(binding());
    apply(&mut f, 43, vec![Mutation::Status(person(1), false)]);
    f.authority = Authority::Administrator(admin());
    f.lookup.control = plan.control;
    assert_eq!(decide(&f, &approve), Decision::ControlReplay(plan.report));
    assert!(f.blocks.contains_key(&person(1)));
    f.lookup.control = None;
    refuses(
        &f,
        &Input::ApproveRecovery(control(801), recovery),
        Reason::Stale,
    );
}

#[test]
fn newer_activity_invalidates_old_approval_even_for_the_same_withdrawal() {
    let mut f = facts();
    apply(&mut f, 41, vec![upsert(1, Some(false))]);
    apply(&mut f, 42, vec![upsert(1, Some(true))]);
    let old = approval(&f, 42);
    apply(&mut f, 43, vec![upsert(1, Some(true))]);
    f.authority = Authority::Administrator(admin());
    refuses(&f, &Input::ApproveRecovery(control(90), old), Reason::Stale);
    let mut wrong_block = approval(&f, 43);
    wrong_block.withdrawal = DirectoryRevision(12);
    refuses(
        &f,
        &Input::ApproveRecovery(control(90), wrong_block),
        Reason::Stale,
    );
    assert!(f.blocks.contains_key(&person(1)));
}

#[test]
fn omitted_status_same_position_or_unrelated_epoch_is_not_newer_active_evidence() {
    let mut f = facts();
    apply(
        &mut f,
        41,
        vec![upsert(1, Some(false)), Mutation::Status(person(1), true)],
    );
    apply(&mut f, 42, vec![upsert(1, None)]);
    f.authority = Authority::Administrator(admin());
    for position in [41, 42] {
        refuses(
            &f,
            &Input::ApproveRecovery(control(90), approval(&f, position)),
            Reason::Stale,
        );
    }
    f.head.binding.epoch = Epoch(6);
    f.head.needs_cut = true;
    f.head.cursor = Position(0);
    f.authority = Authority::Workload(f.head.binding);
    let mut write = delta(1, vec![upsert(1, Some(true))]);
    write.envelope.binding = f.head.binding;
    refuses(&f, &Input::Delta(write), Reason::Conflict);
    let cut = scan(&mut f, 100, 1);
    publish(&mut f, &Input::FinishCut(cut));
    assert!(!f.head.needs_cut);
    f.authority = Authority::Administrator(admin());
    refuses(
        &f,
        &Input::ApproveRecovery(control(91), approval(&f, 100)),
        Reason::Stale,
    );
}
