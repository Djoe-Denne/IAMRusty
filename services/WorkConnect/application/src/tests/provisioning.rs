use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rustycog::command::{Command, CommandContext, CommandError, GenericCommandService};
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        Admin, AdminPrincipal, Attributes, Authority, Binding, Claim, ConfigRevision, Control,
        Counts, Coverage, Cut, Delta, DirectoryRevision, Edge, Entry, Envelope, Epoch, GroupKey,
        Head, Input, Issue, Key, Mutation, Observation, Order, Outcome, PersonKey, Position,
        Reason, Receipt, Recovery, Report, Review, ScimId, Scope, Snapshot, SourceKind,
        MAX_CHANGES, MAX_RECORDS,
    },
};

use crate::command::{
    ApplyProvisioningCommand, ClaimSourceCommand, DrainNextCommand, StageSnapshotCommand,
};

#[derive(Debug, Eq, PartialEq)]
enum Call {
    Claim(
        Admin,
        ConfigRevision,
        Option<Binding>,
        Scope,
        SourceKind,
        [u8; 32],
    ),
    Stage(Cut, Coverage),
    Delta(Delta),
    Finish(Cut),
    Confirm(Control, Review, Cut),
    Recover(Control, Recovery),
    Drain,
}

impl From<&Claim> for Call {
    fn from(request: &Claim) -> Self {
        Self::Claim(
            request.admin,
            request.expected,
            request.reviewed,
            request.scope,
            request.kind,
            request.fingerprint,
        )
    }
}

#[derive(Default)]
pub(super) struct Writer {
    calls: Mutex<Vec<(Authority, Call)>>,
    failure: Option<Reason>,
}

impl Writer {
    fn record(&self, authority: Authority, call: Call) -> Result<(), Reason> {
        self.calls
            .lock()
            .map_err(|_| Reason::Unavailable)?
            .push((authority, call));
        self.failure.map_or(Ok(()), Err)
    }
}

#[async_trait]
impl ProvisioningRepository for Writer {
    async fn scim(
        &self,
        _: Authority,
        _: &work_connect_domain::provisioning::scim::Request,
    ) -> Result<
        work_connect_domain::provisioning::scim::Reply,
        work_connect_domain::provisioning::scim::Problem,
    > {
        Err(work_connect_domain::provisioning::scim::Problem::Unavailable)
    }

    async fn claim(&self, authority: Authority, request: &Claim) -> Result<Head, Reason> {
        self.record(authority, Call::from(request))?;
        Ok(Head {
            binding: binding(),
            cursor: Position(0),
            revision: DirectoryRevision(0),
            needs_cut: false,
        })
    }

    async fn stage(
        &self,
        authority: Authority,
        cut: &Cut,
        coverage: Coverage,
    ) -> Result<(), Reason> {
        self.record(authority, Call::Stage(cut.clone(), coverage))
    }

    async fn apply(&self, authority: Authority, input: &Input) -> Result<Committed, Reason> {
        let report = Report {
            revision: DirectoryRevision(8),
            counts: Counts::default(),
            unresolved: 1,
        };
        let (envelope, order, outcome) = match input {
            Input::Delta(delta) => {
                self.record(authority, Call::Delta(delta.clone()))?;
                (
                    delta.envelope,
                    Order::After(Position(4)),
                    Outcome::PendingGap,
                )
            }
            Input::FinishCut(cut) => {
                self.record(authority, Call::Finish(cut.clone()))?;
                (
                    cut.envelope,
                    Order::Snapshot(cut.run, cut.base),
                    Outcome::PendingReview(report.revision),
                )
            }
            Input::ConfirmCut(control, review, cut) => {
                self.record(authority, Call::Confirm(*control, *review, cut.clone()))?;
                return Ok(Committed::Control(report));
            }
            Input::ApproveRecovery(control, recovery) => {
                self.record(authority, Call::Recover(*control, recovery.clone()))?;
                return Ok(Committed::Control(report));
            }
            Input::Drain(_) => {
                self.record(authority, Call::Drain)?;
                return Err(Reason::Denied);
            }
        };
        Ok(Committed::Source(Receipt {
            envelope,
            order,
            digest: [13; 32],
            outcome,
        }))
    }

    async fn drain_next(&self, authority: Authority) -> Result<Option<Receipt>, Reason> {
        self.record(authority, Call::Drain)?;
        Ok(None)
    }
}

const fn binding() -> Binding {
    Binding {
        scope: Scope {
            organization: Uuid::from_u128(1),
            population: Uuid::from_u128(2),
            source: Uuid::from_u128(3),
        },
        kind: SourceKind::Scim,
        fingerprint: [37; 32],
        epoch: Epoch(1),
        config: ConfigRevision(1),
        enabled: true,
    }
}

fn admin(issuer: &str) -> Admin {
    Admin {
        organization: binding().scope.organization,
        principal: AdminPrincipal::from_verified(issuer, Uuid::from_u128(7))
            .expect("fixture issuer"),
        fence: 17,
    }
}

const fn claim(actor: Admin) -> Claim {
    let source = binding();
    Claim {
        admin: actor,
        expected: ConfigRevision(0),
        reviewed: None,
        scope: source.scope,
        kind: source.kind,
        fingerprint: source.fingerprint,
    }
}

fn cut() -> Cut {
    let mut snapshot = Snapshot::default();
    snapshot
        .groups
        .insert(group(0), Attributes::new(b"private-profile").unwrap());
    Cut {
        envelope: Envelope {
            binding: binding(),
            operation: Uuid::from_u128(8),
            position: Position(5),
        },
        base: Position(4),
        run: Uuid::from_u128(9),
        snapshot,
    }
}

fn group(index: usize) -> GroupKey {
    GroupKey(
        binding().scope,
        Key::Scim(ScimId::new(&format!("private-group-{index}")).unwrap()),
    )
}

fn recovery() -> Recovery {
    Recovery {
        person: PersonKey(
            binding().scope,
            Key::Scim(ScimId::new("private-person").unwrap()),
        ),
        withdrawal: DirectoryRevision(3),
        active: Observation {
            binding: binding(),
            position: Position(5),
        },
    }
}

fn delta() -> Delta {
    Delta {
        envelope: cut().envelope,
        predecessor: Some(Position(4)),
        changes: vec![Mutation::Group(
            work_connect_domain::provisioning::GroupKey(
                binding().scope,
                Key::Scim(ScimId::new("private-resource").expect("fixture key")),
            ),
            Attributes::new(b"private-profile").expect("fixture profile"),
        )],
    }
}

fn service(failure: Option<Reason>) -> (GenericCommandService, Arc<Writer>) {
    let writer = Arc::new(Writer {
        failure,
        ..Writer::default()
    });
    (
        super::registry(std::collections::BTreeMap::new(), writer.clone()).0,
        writer,
    )
}

#[tokio::test]
async fn shared_registry_routes_each_operation_with_the_independent_actor(
) -> Result<(), CommandError> {
    let (registry, writer) = service(None);
    for key in [
        "begin_authorization",
        "provisioning_claim",
        "provisioning_stage",
        "provisioning_apply",
        "provisioning_drain_next",
    ] {
        assert!(registry.supports_command(key));
    }
    let actor = admin("https://admin.example");
    let user = Authority::Administrator(actor);
    let source = Authority::Workload(binding());
    let coverage = Coverage::Incomplete(Issue::Interrupted);
    let mut previous = binding();
    previous.scope.source = Uuid::from_u128(77);
    let request = Claim {
        reviewed: Some(previous),
        expected: previous.config,
        ..claim(actor)
    };
    let head = registry
        .execute_once(
            ClaimSourceCommand::new(user, request),
            CommandContext::new(),
        )
        .await?;
    assert_eq!(head.binding, binding());
    registry
        .execute_once(
            StageSnapshotCommand::new(source, cut(), coverage),
            CommandContext::new(),
        )
        .await?;
    let result = registry
        .execute_once(
            ApplyProvisioningCommand::new(source, Input::Delta(delta())),
            CommandContext::new(),
        )
        .await?;
    assert!(matches!(result, Committed::Source(r) if r.outcome == Outcome::PendingGap));
    let finish = ApplyProvisioningCommand::new(source, Input::FinishCut(cut()));
    let candidate = registry.execute_once(finish, CommandContext::new()).await?;
    assert!(
        matches!(candidate, Committed::Source(r) if r.order == Order::Snapshot(cut().run, cut().base))
    );
    let control = Control {
        id: Uuid::from_u128(10),
        admin: actor,
    };
    let review = Review {
        revision: DirectoryRevision(7),
        digest: [4; 32],
    };
    let approved = registry
        .execute_once(
            ApplyProvisioningCommand::new(user, Input::ConfirmCut(control, review, cut())),
            CommandContext::new(),
        )
        .await?;
    assert!(matches!(approved, Committed::Control(r) if r.revision == DirectoryRevision(8)));
    let lift = Control {
        id: Uuid::from_u128(11),
        admin: actor,
    };
    let recover = ApplyProvisioningCommand::new(user, Input::ApproveRecovery(lift, recovery()));
    assert_eq!(
        registry
            .execute_once(recover, CommandContext::new())
            .await?,
        approved
    );
    assert_eq!(
        registry
            .execute_once(DrainNextCommand::new(source), CommandContext::new())
            .await?,
        None
    );
    assert_eq!(
        *writer.calls.lock().unwrap(),
        [
            (user, Call::from(&request)),
            (source, Call::Stage(cut(), coverage)),
            (source, Call::Delta(delta())),
            (source, Call::Finish(cut())),
            (user, Call::Confirm(control, review, cut())),
            (user, Call::Recover(lift, recovery())),
            (source, Call::Drain),
        ]
    );
    Ok(())
}

async fn denied<C: Command + 'static>(registry: &GenericCommandService, command: C) {
    let debug = format!("{command:?}");
    for private in [
        "private-resource",
        "private-profile",
        "principal",
        "fingerprint",
        "authority",
    ] {
        assert!(!debug.contains(private));
    }
    assert!(!debug.contains(&binding().scope.organization.to_string()));
    assert!(!debug.contains(&cut().envelope.operation.to_string()));
    let error = registry.execute_once(command, CommandContext::new()).await;
    assert!(
        matches!(error, Err(CommandError::Authentication { code, message })
        if code == "provisioning_denied" && message == "Provisioning denied")
    );
}

#[tokio::test]
async fn foreign_or_wrong_authority_never_reaches_even_a_permissive_writer() {
    let (registry, writer) = service(None);
    let actor = admin("https://one.example");
    let other = Authority::Administrator(admin("https://two.example"));
    let source = Authority::Workload(binding());
    denied(&registry, ClaimSourceCommand::new(other, claim(actor))).await;
    denied(&registry, DrainNextCommand::new(other)).await;
    denied(
        &registry,
        StageSnapshotCommand::new(Authority::Denied, cut(), Coverage::Complete),
    )
    .await;
    let mut foreign = binding();
    foreign.scope.organization = Uuid::from_u128(123);
    denied(
        &registry,
        StageSnapshotCommand::new(Authority::Workload(foreign), cut(), Coverage::Complete),
    )
    .await;
    let mut wrong_epoch = binding();
    wrong_epoch.epoch = Epoch(2);
    denied(
        &registry,
        ApplyProvisioningCommand::new(Authority::Workload(wrong_epoch), Input::Delta(delta())),
    )
    .await;
    let mut mixed = delta();
    let person = PersonKey(
        foreign.scope,
        Key::Scim(ScimId::new("private-resource").unwrap()),
    );
    let mut cross_scope = cut();
    cross_scope
        .snapshot
        .edges
        .insert(work_connect_domain::provisioning::Edge(
            work_connect_domain::provisioning::GroupKey(binding().scope, person.1.clone()),
            person.clone(),
        ));
    denied(
        &registry,
        StageSnapshotCommand::new(source, cross_scope, Coverage::Complete),
    )
    .await;
    mixed.changes.push(Mutation::DeletePerson(person.clone()));
    let control = Control {
        id: Uuid::from_u128(11),
        admin: actor,
    };
    let proof = Recovery {
        person,
        withdrawal: DirectoryRevision(1),
        active: Observation {
            binding: binding(),
            position: Position(5),
        },
    };
    let review = Review {
        revision: DirectoryRevision(7),
        digest: [4; 32],
    };
    for (authority, input) in [
        (source, Input::Delta(mixed)),
        (source, Input::Drain(delta())),
        (other, Input::FinishCut(cut())),
        (other, Input::ConfirmCut(control, review, cut())),
        (
            Authority::Administrator(actor),
            Input::ApproveRecovery(control, proof),
        ),
    ] {
        denied(&registry, ApplyProvisioningCommand::new(authority, input)).await;
    }
    assert!(writer.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn disabled_source_and_foreign_review_are_denied_before_writer_access() {
    let (registry, writer) = service(None);
    let actor = admin("https://admin.example");
    let user = Authority::Administrator(actor);
    let mut previous = binding();
    previous.scope.population = Uuid::from_u128(99);
    let request = Claim {
        reviewed: Some(previous),
        expected: previous.config,
        ..claim(actor)
    };
    denied(&registry, ClaimSourceCommand::new(user, request)).await;

    let disabled = Binding {
        enabled: false,
        ..binding()
    };
    let source = Authority::Workload(disabled);
    let mut scan = cut();
    scan.envelope.binding = disabled;
    let mut change = delta();
    change.envelope.binding = disabled;
    let mut proof = recovery();
    proof.active.binding = disabled;
    let control = Control {
        id: Uuid::from_u128(12),
        admin: actor,
    };
    let review = Review {
        revision: DirectoryRevision(7),
        digest: [4; 32],
    };
    denied(&registry, DrainNextCommand::new(source)).await;
    denied(
        &registry,
        StageSnapshotCommand::new(source, scan.clone(), Coverage::Complete),
    )
    .await;
    for (authority, input) in [
        (source, Input::Delta(change)),
        (source, Input::FinishCut(scan.clone())),
        (user, Input::ConfirmCut(control, review, scan)),
        (user, Input::ApproveRecovery(control, proof)),
    ] {
        denied(&registry, ApplyProvisioningCommand::new(authority, input)).await;
    }
    assert!(writer.calls.lock().unwrap().is_empty());
}

fn full_cut() -> Cut {
    let mut scan = cut();
    let attributes = Attributes::new(b"profile").unwrap();
    for index in 1..MAX_RECORDS - 2 {
        scan.snapshot
            .groups
            .insert(group(index), attributes.clone());
    }
    let person = recovery().person;
    scan.snapshot.people.insert(
        person.clone(),
        Entry {
            attributes,
            active: Some(true),
        },
    );
    scan.snapshot.edges.insert(Edge(group(0), person));
    scan
}

#[tokio::test]
async fn exact_limits_reach_the_writer_but_one_extra_change_or_record_does_not() {
    let (registry, writer) = service(None);
    let source = Authority::Workload(binding());
    let mut changes = delta();
    let operation = Mutation::Status(recovery().person, true);
    changes.changes.resize(MAX_CHANGES, operation.clone());
    let mut scan = full_cut();
    for at_limit in [true, false] {
        if !at_limit {
            changes.changes.push(operation.clone());
            scan.snapshot
                .groups
                .insert(group(MAX_RECORDS), Attributes::new(b"extra").unwrap());
        }
        let delta_command = ApplyProvisioningCommand::new(source, Input::Delta(changes.clone()));
        let stage = StageSnapshotCommand::new(source, scan.clone(), Coverage::Complete);
        let finish = ApplyProvisioningCommand::new(source, Input::FinishCut(scan.clone()));
        for result in [
            registry
                .execute_once(delta_command, CommandContext::new())
                .await
                .map(|_| ()),
            registry.execute_once(stage, CommandContext::new()).await,
            registry
                .execute_once(finish, CommandContext::new())
                .await
                .map(|_| ()),
        ] {
            if at_limit {
                assert!(result.is_ok());
            } else {
                assert!(
                    matches!(result, Err(CommandError::Infrastructure { code, .. })
                    if code == "work_connect_unavailable")
                );
            }
        }
        assert_eq!(writer.calls.lock().unwrap().len(), 3);
    }
}

#[tokio::test]
async fn every_issue_has_a_stable_redacted_code_in_both_categories() {
    let source = Authority::Workload(binding());
    for (issue, suffix) in [
        (Issue::Interrupted, "interrupted"),
        (Issue::Visibility, "visibility"),
        (Issue::Pages, "pages"),
        (Issue::Proof, "proof"),
        (Issue::Missing, "missing"),
        (Issue::Ambiguous, "ambiguous"),
        (Issue::Nested, "nested"),
    ] {
        for (reason, category, input) in [
            (Reason::Invalid(issue), "invalid", Input::Delta(delta())),
            (
                Reason::Incomplete(issue),
                "incomplete",
                Input::FinishCut(cut()),
            ),
        ] {
            let (registry, _) = service(Some(reason));
            let command = ApplyProvisioningCommand::new(source, input);
            let error = registry
                .execute_once(command, CommandContext::new())
                .await
                .unwrap_err();
            assert_eq!(error.code(), format!("provisioning_{category}_{suffix}"));
            assert!(!format!("{error:?}").contains("private-"));
            assert!(!error
                .message()
                .contains(&binding().scope.organization.to_string()));
        }
    }
}

#[tokio::test]
async fn unavailable_writer_is_called_once_per_claim_stage_and_drain() {
    let (registry, writer) = service(Some(Reason::Unavailable));
    let actor = admin("https://admin.example");
    let user = Authority::Administrator(actor);
    let source = Authority::Workload(binding());
    let start = ClaimSourceCommand::new(user, claim(actor));
    let stage = StageSnapshotCommand::new(source, cut(), Coverage::Complete);
    let drain = DrainNextCommand::new(source);
    for error in [
        registry
            .execute_once(start, CommandContext::new())
            .await
            .unwrap_err(),
        registry
            .execute_once(stage, CommandContext::new())
            .await
            .unwrap_err(),
        registry
            .execute_once(drain, CommandContext::new())
            .await
            .unwrap_err(),
    ] {
        assert!(
            matches!(error, CommandError::Infrastructure { code, .. } if code == "work_connect_unavailable")
        );
    }
    assert_eq!(
        *writer.calls.lock().unwrap(),
        [
            (user, Call::from(&claim(actor))),
            (source, Call::Stage(cut(), Coverage::Complete)),
            (source, Call::Drain),
        ]
    );
}

#[tokio::test]
async fn writer_failures_are_bounded_and_never_replayed_with_retries_enabled() {
    let source = Authority::Workload(binding());
    for (reason, code) in [
        (Reason::Denied, "provisioning_denied"),
        (
            Reason::Invalid(Issue::Nested),
            "provisioning_invalid_nested",
        ),
        (Reason::Conflict, "provisioning_conflict"),
        (Reason::Stale, "provisioning_stale"),
        (
            Reason::Incomplete(Issue::Visibility),
            "provisioning_incomplete_visibility",
        ),
        (Reason::Unavailable, "work_connect_unavailable"),
    ] {
        let (registry, writer) = service(Some(reason));
        let command = ApplyProvisioningCommand::new(source, Input::Delta(delta()));
        let error = registry
            .execute_once(command, CommandContext::new())
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
        assert!(!format!("{error:?}").contains("private-"));
        assert!(matches!(
            (reason, error),
            (Reason::Denied, CommandError::Authentication { .. })
                | (Reason::Invalid(_), CommandError::Validation { .. })
                | (Reason::Unavailable, CommandError::Infrastructure { .. })
                | (
                    Reason::Conflict | Reason::Stale | Reason::Incomplete(_),
                    CommandError::Business { .. }
                )
        ));
        assert_eq!(writer.calls.lock().unwrap().len(), 1);
    }
}
