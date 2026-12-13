use std::collections::BTreeMap;

use rustycog::permission::PrincipalRef;
use uuid::Uuid;

use super::{
    Administration, ApprovedSlot, Change, Decision, Fact, Operation, Policy, Refusal, Registration,
    TestOutcome, TestReport, WriterSnapshot,
};

const NOW: i64 = 1_800_000_000;
const TEST: Uuid = Uuid::from_u128(101);
const CREATE: Change<'static> = Change::Create { label: "Research" };
const DRAFT: Change<'static> = Change::Draft {
    label: "Engineering",
    configuration_version: 2,
};

fn registration() -> Registration {
    Registration {
        organization_id: Uuid::from_u128(1),
        registration_id: Uuid::from_u128(2),
        connection_id: Uuid::from_u128(3),
        authority_id: Uuid::from_u128(4),
        authority_fingerprint: [5; 32],
        issuer_fingerprint: [6; 32],
        slug_fingerprint: [7; 32],
    }
}

fn admin(issuer: &str, subject: u128) -> PrincipalRef {
    PrincipalRef::new(issuer, Uuid::from_u128(subject)).unwrap()
}

fn snapshot<'a>(
    principal: &'a PrincipalRef,
    versions: &'a BTreeMap<u64, [u8; 32]>,
) -> WriterSnapshot<'a> {
    WriterSnapshot {
        slot: ApprovedSlot {
            registration: registration(),
            default_version: 1,
            versions,
        },
        authorization: Administration::Current {
            organization_id: registration().organization_id,
            principal,
        },
        now: NOW,
        current: None,
        receipt: None,
    }
}

fn operation(view: WriterSnapshot<'_>) -> Operation {
    let expected_version = view.current.map(Policy::version);
    Operation {
        id: Uuid::from_u128(500 + u128::from(expected_version.unwrap_or_default())),
        correlation_id: Uuid::from_u128(900),
        expected_version,
    }
}

fn apply(view: WriterSnapshot<'_>, change: Change<'_>) -> Policy {
    let decision = view.decide(operation(view), change).unwrap();
    let next = decision.write.unwrap();
    assert_eq!(next.version(), view.current.map_or(1, |p| p.version() + 1));
    assert_eq!(decision.receipt.audit.version, next.version());
    next
}

fn refuse(result: Result<Decision, Refusal>, expected: Refusal) {
    assert_eq!(result.err(), Some(expected));
}

fn reject(view: WriterSnapshot<'_>, change: Change<'_>, expected: Refusal) {
    refuse(view.decide(operation(view), change), expected);
}

fn begin(revision: u64) -> Change<'static> {
    Change::Test {
        revision,
        test_id: TEST,
        expires_at: NOW + 60,
    }
}

fn finish(report: &TestReport) -> Change<'_> {
    Change::Finish {
        test_id: TEST,
        report: Some(report),
    }
}

fn verify(view: WriterSnapshot<'_>, revision: u64) -> Policy {
    let testing = apply(view, begin(revision));
    let pending = WriterSnapshot {
        current: Some(&testing),
        ..view
    };
    let report = TestReport {
        binding: pending.test_binding(TEST).unwrap(),
        outcome: TestOutcome::Passed,
    };
    apply(pending, finish(&report))
}

fn enable(view: WriterSnapshot<'_>, revision: u64) -> Policy {
    let verified = verify(view, revision);
    apply(
        WriterSnapshot {
            current: Some(&verified),
            ..view
        },
        Change::Enable { revision },
    )
}

#[test]
fn malformed_requests_cannot_create_or_replace_a_policy() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32])]);
    let mut view = snapshot(&principal, &versions);
    let mut invalid = operation(view);
    invalid.id = Uuid::nil();
    refuse(view.decide(invalid, CREATE), Refusal::OperationConflict);
    for label in ["", "  ", "A\nB", &"x".repeat(129)] {
        reject(
            view,
            Change::Create { label },
            Refusal::InvalidConfiguration,
        );
    }
    let mut unavailable = view;
    unavailable.slot.default_version = 2;
    reject(unavailable, CREATE, Refusal::InvalidConfiguration);
    let draft = apply(view, CREATE);
    let missing_version = operation(view);
    view.current = Some(&draft);
    refuse(view.decide(missing_version, CREATE), Refusal::StaleVersion);
    reject(view, CREATE, Refusal::InvalidTransition);
    reject(view, Change::Suspend, Refusal::InvalidTransition);
    for expires_at in [NOW, NOW + 601] {
        let test = Change::Test {
            revision: 1,
            test_id: TEST,
            expires_at,
        };
        reject(view, test, Refusal::InvalidTest);
    }
}

#[test]
fn inactive_creation_and_a_failed_replacement_never_admit_the_candidate() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    assert_eq!(draft.revision(), 1);
    assert!(draft.admission(view.slot).is_none());
    view.current = Some(&draft);
    reject(view, Change::Enable { revision: 1 }, Refusal::NotVerified);

    let live = enable(view, 1);
    let fence = live.admission(view.slot).unwrap();
    assert_eq!(live.active().unwrap().label(), "Research");
    view.current = Some(&live);
    let revised = apply(view, DRAFT);
    view.current = Some(&revised);
    let testing = apply(view, begin(2));
    view.current = Some(&testing);
    let report = TestReport {
        binding: view.test_binding(TEST).unwrap(),
        outcome: TestOutcome::Failed,
    };
    let decision = view.decide(operation(view), finish(&report)).unwrap();
    assert_eq!(
        decision.receipt.audit.fact,
        Fact::TestFinished(TestOutcome::Failed)
    );
    assert_eq!(decision.receipt.audit.previous_active_revision, Some(1));
    assert_eq!(decision.receipt.audit.revision, 2);
    let failed = decision.write.unwrap();
    for policy in [&revised, &testing, &failed] {
        view.current = Some(policy);
        assert!(policy.admission(view.slot) == Some(fence));
        reject(view, Change::Enable { revision: 2 }, Refusal::NotVerified);
    }
    let replacement = enable(view, 2);
    assert_eq!(replacement.active().unwrap().label(), "Engineering");
    assert!(replacement.admission(view.slot).unwrap() != fence);
}

#[test]
fn current_scoped_administration_and_exact_authority_are_mandatory() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let denied = WriterSnapshot {
        authorization: Administration::Denied,
        ..view
    };
    reject(denied, CREATE, Refusal::Unauthorized);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let live = enable(view, 1);
    view.current = Some(&live);
    for authorization in [
        Administration::Denied,
        Administration::Current {
            organization_id: Uuid::from_u128(99),
            principal: &principal,
        },
    ] {
        let other = WriterSnapshot {
            authorization,
            ..view
        };
        reject(other, Change::Suspend, Refusal::Unauthorized);
    }
    let other = Uuid::from_u128(99);
    let slot = registration();
    for registration in [
        Registration {
            organization_id: other,
            ..slot
        },
        Registration {
            registration_id: other,
            ..slot
        },
        Registration {
            connection_id: other,
            ..slot
        },
        Registration {
            authority_id: other,
            ..slot
        },
        Registration {
            authority_fingerprint: [9; 32],
            ..slot
        },
    ] {
        let mut changed = view;
        changed.slot.registration = registration;
        changed.authorization = Administration::Current {
            organization_id: registration.organization_id,
            principal: &principal,
        };
        reject(changed, DRAFT, Refusal::WrongRegistration);
        assert!(live.admission(changed.slot).is_none());
    }
    assert!(live.admission(view.slot).is_some());
}

#[test]
fn a_new_draft_or_changed_deployment_invalidates_the_pending_return() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let testing = apply(view, begin(1));
    view.current = Some(&testing);
    let report = TestReport {
        binding: view.test_binding(TEST).unwrap(),
        outcome: TestOutcome::Passed,
    };
    let action = finish(&report);
    let denied = WriterSnapshot {
        authorization: Administration::Denied,
        ..view
    };
    reject(denied, action, Refusal::Unauthorized);
    let changed = BTreeMap::from([(1, [9; 32])]);
    let mut stale = view;
    stale.slot.versions = &changed;
    reject(stale, action, Refusal::InvalidConfiguration);
    let revised = apply(view, DRAFT);
    view.current = Some(&revised);
    reject(view, action, Refusal::InvalidTest);
}

#[test]
fn only_the_initiator_can_credit_one_current_unexpired_test_return() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let testing = apply(view, begin(1));
    view.current = Some(&testing);
    let report = TestReport {
        binding: view.test_binding(TEST).unwrap(),
        outcome: TestOutcome::Passed,
    };
    assert!(testing.admission(view.slot).is_none());
    assert!(view.test_binding(Uuid::from_u128(102)).is_err());
    let missing = Change::Finish {
        test_id: TEST,
        report: None,
    };
    reject(view, missing, Refusal::InvalidTest);
    let mut foreign = snapshot(&principal, &versions);
    foreign.slot.registration.authority_id = Uuid::from_u128(99);
    let foreign_draft = apply(foreign, CREATE);
    foreign.current = Some(&foreign_draft);
    let foreign_testing = apply(foreign, begin(1));
    foreign.current = Some(&foreign_testing);
    let unrelated = TestReport {
        binding: foreign.test_binding(TEST).unwrap(),
        outcome: TestOutcome::Passed,
    };
    reject(view, finish(&unrelated), Refusal::InvalidTest);
    for other in [
        admin("https://other.example", 7),
        admin("https://platform.example", 8),
    ] {
        let stranger = WriterSnapshot {
            authorization: Administration::Current {
                organization_id: registration().organization_id,
                principal: &other,
            },
            ..view
        };
        assert!(stranger.test_binding(TEST).is_err());
        reject(stranger, finish(&report), Refusal::InvalidTest);
    }
    let expired = WriterSnapshot {
        now: NOW + 60,
        ..view
    };
    reject(expired, finish(&report), Refusal::InvalidTest);
    let verified = apply(view, finish(&report));
    view.current = Some(&verified);
    assert!(verified.admission(view.slot).is_none());
    reject(view, finish(&report), Refusal::InvalidTest);
    let expired = WriterSnapshot {
        now: NOW + 60,
        ..view
    };
    reject(
        expired,
        Change::Enable { revision: 1 },
        Refusal::NotVerified,
    );
    let retest = apply(view, begin(1));
    view.current = Some(&retest);
    reject(view, finish(&report), Refusal::InvalidTest);
    reject(view, Change::Enable { revision: 1 }, Refusal::NotVerified);
}

#[test]
fn only_the_exact_deployed_material_and_latest_revision_can_be_enabled() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let unapproved = Change::Draft {
        label: "Other",
        configuration_version: 3,
    };
    reject(view, unapproved, Refusal::InvalidConfiguration);
    let verified = verify(view, 1);
    view.current = Some(&verified);
    let changed = BTreeMap::from([(1, [9; 32])]);
    let mut stale = view;
    stale.slot.versions = &changed;
    reject(
        stale,
        Change::Enable { revision: 1 },
        Refusal::InvalidConfiguration,
    );
    reject(stale, begin(1), Refusal::InvalidConfiguration);
    let live = apply(view, Change::Enable { revision: 1 });
    assert!(live.admission(stale.slot).is_none());
    let revised = apply(view, DRAFT);
    view.current = Some(&revised);
    reject(view, begin(1), Refusal::WrongRevision);
    reject(view, Change::Enable { revision: 2 }, Refusal::NotVerified);
    let new_pass = verify(view, 2);
    view.current = Some(&new_pass);
    reject(view, Change::Enable { revision: 1 }, Refusal::WrongRevision);
}

#[test]
fn suspension_fences_in_flight_work_even_after_reenabling_the_same_revision() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let first = enable(view, 1);
    let old = first.admission(view.slot).unwrap();
    view.current = Some(&first);
    let pass = verify(view, 1);
    view.current = Some(&pass);
    let suspended = apply(view, Change::Suspend);
    assert!(suspended.admission(view.slot).is_none());
    assert_eq!(suspended.generation(), first.generation() + 1);
    view.current = Some(&suspended);
    reject(view, Change::Enable { revision: 1 }, Refusal::NotVerified);
    let resumed = enable(view, 1);
    assert_eq!(resumed.revision(), first.revision());
    assert_eq!(resumed.generation(), suspended.generation() + 1);
    assert!(resumed.admission(view.slot).unwrap() != old);
    view.current = Some(&resumed);
    let revoked = apply(view, Change::Revoke);
    assert_eq!(revoked.generation(), resumed.generation() + 1);
    assert!(revoked.admission(view.slot).is_none());
    view.current = Some(&revoked);
    for action in [
        CREATE,
        begin(1),
        Change::Enable { revision: 1 },
        Change::Revoke,
    ] {
        reject(view, action, Refusal::Revoked);
    }
}

#[test]
fn rollback_copies_only_an_approved_activation_into_a_new_untested_revision() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32]), (2, [2; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let first = enable(view, 1);
    let source = first.active().unwrap();
    view.current = Some(&first);
    let second = apply(view, DRAFT);
    view.current = Some(&second);
    let live = enable(view, 2);
    view.current = Some(&live);
    let rollback = Change::Rollback {
        revision: 1,
        source: Some(source),
    };
    let retired = BTreeMap::from([(2, [2; 32])]);
    let mut restricted = view;
    restricted.slot.versions = &retired;
    reject(restricted, rollback, Refusal::InvalidConfiguration);
    let mut foreign = snapshot(&principal, &versions);
    foreign.slot.registration.authority_id = Uuid::from_u128(99);
    let foreign_draft = apply(foreign, CREATE);
    foreign.current = Some(&foreign_draft);
    let foreign_live = enable(foreign, 1);
    let wrong = Change::Rollback {
        revision: 1,
        source: foreign_live.active(),
    };
    reject(view, wrong, Refusal::WrongRevision);
    reject(
        view,
        Change::Rollback {
            revision: 1,
            source: live.active(),
        },
        Refusal::WrongRevision,
    );
    let rolled = apply(view, rollback);
    assert_eq!(rolled.revision(), 3);
    assert!(rolled.admission(view.slot) == live.admission(view.slot));
    view.current = Some(&rolled);
    reject(view, Change::Enable { revision: 3 }, Refusal::NotVerified);
    let restored = enable(view, 3);
    assert_eq!(restored.active().unwrap().label(), "Research");
    assert_eq!(restored.admission(view.slot).unwrap().material, [1; 32]);
    assert!(restored.admission(view.slot) != first.admission(view.slot));
}

#[test]
fn exact_retries_recover_the_original_receipt_without_repeating_the_test_or_write() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32])]);
    let mut view = snapshot(&principal, &versions);
    let draft = apply(view, CREATE);
    view.current = Some(&draft);
    let op = operation(view);
    let decision = view.decide(op, begin(1)).unwrap();
    let winner = decision.write.unwrap();
    view.current = Some(&winner);
    let loser = Operation {
        id: Uuid::from_u128(700),
        ..op
    };
    refuse(view.decide(loser, Change::Revoke), Refusal::StaleVersion);
    view.receipt = Some(&decision.receipt);
    view.now += 90;
    let retry = Operation {
        correlation_id: Uuid::from_u128(901),
        ..op
    };
    let regenerated = Change::Test {
        revision: 1,
        test_id: Uuid::from_u128(102),
        expires_at: view.now + 60,
    };
    let recovered = view.decide(retry, regenerated).unwrap();
    assert!(recovered.write.is_none());
    assert_eq!(recovered.receipt.audit, decision.receipt.audit);
    assert_eq!(
        recovered.receipt.audit.fact,
        Fact::TestStarted {
            test_id: TEST,
            expires_at: NOW + 60
        }
    );
    refuse(view.decide(op, begin(2)), Refusal::OperationConflict);
    refuse(view.decide(loser, begin(1)), Refusal::OperationConflict);
    let mut foreign = snapshot(&principal, &versions);
    foreign.slot.registration.registration_id = Uuid::from_u128(779);
    let other_draft = apply(foreign, CREATE);
    foreign.current = Some(&other_draft);
    foreign.receipt = view.receipt;
    refuse(foreign.decide(op, begin(1)), Refusal::OperationConflict);
    refuse(view.decide(op, Change::Revoke), Refusal::OperationConflict);
    let changed = Operation {
        expected_version: Some(winner.version()),
        ..op
    };
    refuse(view.decide(changed, begin(1)), Refusal::OperationConflict);
    let other = admin("https://other.example", 7);
    view.authorization = Administration::Current {
        organization_id: registration().organization_id,
        principal: &other,
    };
    refuse(view.decide(op, begin(1)), Refusal::OperationConflict);
    view.authorization = Administration::Denied;
    refuse(view.decide(op, begin(1)), Refusal::Unauthorized);
}

#[test]
fn receipt_binds_the_label_but_audit_exposes_only_opaque_facts() {
    let principal = admin("https://platform.example", 7);
    let versions = BTreeMap::from([(1, [1; 32])]);
    let mut view = snapshot(&principal, &versions);
    let op = operation(view);
    let created = view.decide(op, CREATE).unwrap();
    let audit = created.receipt.audit;
    assert_eq!(audit.organization_id, registration().organization_id);
    assert_eq!(audit.operation_id, op.id);
    assert_eq!(audit.correlation_id, op.correlation_id);
    assert_eq!(audit.at, NOW);
    let text = format!("{audit:?}");
    let subject = principal.subject.to_string();
    for sensitive in ["Research", principal.issuer.as_str(), subject.as_str()] {
        assert!(!text.contains(sensitive));
    }
    view.receipt = Some(&created.receipt);
    view.current = created.write.as_ref();
    let different = Change::Create { label: "Different" };
    refuse(view.decide(op, different), Refusal::OperationConflict);
}
