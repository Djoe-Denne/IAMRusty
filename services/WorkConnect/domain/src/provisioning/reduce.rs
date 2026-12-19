use super::projection::{bounded, validate_keys, Projection};
use super::{
    digest, Activity, Authority, Binding, Control, ControlReceipt, Coverage, Cut, Decision, Delta,
    Directory, DirectoryRevision, Facts, Head, Input, Issue, Mutation, Observation, Order, Outcome,
    PersonKey, Position, Publication, Reason, Receipt, Recovery, Report, Review, MAX_CHANGES,
    MAX_PENDING, MAX_RECORDS,
};

pub(super) fn step(facts: &Facts, input: &Input) -> Result<Decision, Reason> {
    match input {
        Input::Delta(change) => delta(facts, change, false),
        Input::Drain(change) => delta(facts, change, true),
        Input::FinishCut(cut) => finish(facts, cut, None),
        Input::ConfirmCut(control, review, cut) => finish(facts, cut, Some((*control, *review))),
        Input::ApproveRecovery(control, proof) => recover(facts, *control, proof),
    }
}

/// Check the locked binding and independent authority before loading any receipt.
///
/// # Errors
/// Rejects foreign, disabled, unauthorized or superseded operations.
pub fn admit(facts: &Facts, requested: Binding, control: Option<Control>) -> Result<(), Reason> {
    let current = facts.head.binding;
    let authorized = match (facts.authority, control) {
        (Authority::Workload(binding), None) => binding == requested,
        (Authority::Administrator(admin), Some(action)) => {
            admin == action.admin && admin.organization == current.scope.organization
        }
        _ => false,
    };
    if !authorized
        || !current.enabled
        || !requested.enabled
        || current.scope.organization != requested.scope.organization
        || current.scope.population != requested.scope.population
        || (current.epoch == requested.epoch && current.scope.source != requested.scope.source)
    {
        return Err(Reason::Denied);
    }
    if requested != current {
        return Err(Reason::Stale);
    }
    Ok(())
}

fn existing(facts: &Facts, request: &Receipt) -> Result<Option<Receipt>, Reason> {
    existing_receipt(facts.lookup.operation, facts.lookup.position, request)
}

fn existing_receipt(
    by_operation: Option<Receipt>,
    by_position: Option<Receipt>,
    request: &Receipt,
) -> Result<Option<Receipt>, Reason> {
    if let (Some(operation), Some(position)) = (by_operation, by_position) {
        if operation != position {
            return Err(Reason::Conflict);
        }
    }
    let Some(found) = by_operation.or(by_position) else {
        return Ok(None);
    };
    if found.envelope.binding != request.envelope.binding
        || found.envelope.position != request.envelope.position
        || found.order != request.order
        || found.digest != request.digest
    {
        return Err(Reason::Conflict);
    }
    Ok(Some(found))
}

fn existing_review(facts: &Facts, request: &Receipt) -> Result<Option<Receipt>, Reason> {
    // An operation alias cannot change namespaces to refer to unrelated content.
    existing_receipt(facts.lookup.operation, None, request)?;
    let mut review = existing_receipt(
        facts
            .lookup
            .review_operation
            .or(facts.lookup.review_position),
        None,
        request,
    )?;
    if let Some(review) = &mut review {
        if matches!(review.outcome, Outcome::PendingReview(rev) if rev != facts.head.revision) {
            review.outcome = Outcome::Superseded;
        }
    }
    Ok(review)
}

fn previous_control(
    facts: &Facts,
    control: Control,
    digest: [u8; 32],
) -> Result<Option<Decision>, Reason> {
    let Some(prior) = facts.lookup.control else {
        return Ok(None);
    };
    if prior.control != control || prior.digest != digest {
        return Err(Reason::Conflict);
    }
    Ok(Some(Decision::ControlReplay(prior.report)))
}

fn delta(facts: &Facts, change: &Delta, drain: bool) -> Result<Decision, Reason> {
    let envelope = change.envelope;
    admit(facts, envelope.binding, None)?;
    if facts.lookup.review_operation.is_some() {
        return Err(Reason::Conflict);
    }
    if change.changes.len() > MAX_CHANGES {
        return Err(Reason::Unavailable);
    }
    let predecessor = change.predecessor.ok_or(Reason::Conflict)?;
    let receipt = Receipt {
        envelope,
        order: Order::After(predecessor),
        digest: digest::delta(change, predecessor),
        outcome: Outcome::PendingGap,
    };
    let prior = existing(facts, &receipt)?;
    if drain {
        if prior != Some(receipt)
            || facts.pending.get(&predecessor) != Some(&envelope.position)
            || predecessor != facts.head.cursor
        {
            return Err(Reason::Conflict);
        }
    } else if let Some(found) = prior {
        return Ok(Decision::Replay {
            receipt: found,
            alias: envelope.operation,
        });
    }
    if envelope.position <= facts.head.cursor {
        return Err(Reason::Stale);
    }
    if change.changes.is_empty()
        || (facts.head.needs_cut && !deactivation_before_first_cut(facts, change, predecessor))
    {
        return Err(Reason::Conflict);
    }
    check_order(facts, predecessor, envelope.position, drain)?;
    bounded(&facts.directory)?;
    validate_keys(facts, change)?;
    if predecessor > facts.head.cursor {
        if facts.pending.len() >= MAX_PENDING {
            return Err(Reason::Unavailable);
        }
        return Ok(Decision::Hold(receipt));
    }
    let mut plan = project(facts, envelope.position, false)?;
    plan.delta(facts, change)?;
    Ok(publish(facts, plan, Some(receipt), None, None))
}

fn deactivation_before_first_cut(facts: &Facts, delta: &Delta, predecessor: Position) -> bool {
    predecessor == facts.head.cursor
        && delta.changes.iter().all(|change| {
            matches!(change, Mutation::Status(key, false)
                if key.0 == facts.head.binding.scope && facts.directory.people.contains_key(key))
        })
}

fn check_order(facts: &Facts, start: Position, end: Position, drain: bool) -> Result<(), Reason> {
    if start < facts.head.cursor || start >= end {
        return Err(Reason::Conflict);
    }
    if facts.pending.len() > MAX_PENDING {
        return Err(Reason::Unavailable);
    }
    for (&from, &to) in &facts.pending {
        if drain && (start, end) == (from, to) {
            continue;
        }
        // A fork or a crossing interval would strand a known predecessor.
        if start < to && from < end {
            return Err(Reason::Conflict);
        }
    }
    Ok(())
}

fn finish(
    facts: &Facts,
    cut: &Cut,
    confirmation: Option<(Control, Review)>,
) -> Result<Decision, Reason> {
    let envelope = cut.envelope;
    admit(
        facts,
        envelope.binding,
        confirmation.map(|(control, _)| control),
    )?;
    let data = &cut.snapshot;
    if data.people.len() + data.groups.len() + data.edges.len() > MAX_RECORDS {
        return Err(Reason::Unavailable);
    }
    let mut candidate = Receipt {
        envelope,
        order: Order::Snapshot(cut.run, cut.base),
        digest: digest::cut(cut),
        outcome: Outcome::PendingReview(facts.head.revision),
    };
    let control = if let Some((action, review)) = confirmation {
        if review.digest != candidate.digest {
            return Err(Reason::Conflict);
        }
        let found = existing_review(facts, &candidate)?;
        let fingerprint = digest::confirmation(envelope, review);
        if let Some(replay) = previous_control(facts, action, fingerprint)? {
            return Ok(replay);
        }
        let found = found.ok_or(Reason::Stale)?;
        if found.outcome != candidate.outcome || review.revision != facts.head.revision {
            return Err(Reason::Stale);
        }
        candidate = found;
        Some((action, fingerprint))
    } else {
        let review = existing_review(facts, &candidate)?;
        let existing = match review {
            Some(receipt) => Some(receipt),
            None => existing(facts, &candidate)?,
        };
        if let Some(receipt) = existing {
            return Ok(Decision::Replay {
                receipt,
                alias: envelope.operation,
            });
        }
        None
    };
    verify_cut(facts, cut, candidate.digest)?;
    let mut plan = project(facts, envelope.position, true)?;
    plan.replace(facts, data)?;
    let empties = !facts.directory.people.is_empty() && data.people.is_empty();
    if empties && control.is_none() {
        return Ok(Decision::Hold(candidate));
    }
    if !empties && control.is_some() {
        return Err(Reason::Conflict);
    }
    Ok(publish(facts, plan, Some(candidate), control, None))
}

fn verify_cut(facts: &Facts, cut: &Cut, digest: [u8; 32]) -> Result<(), Reason> {
    let stage = facts.stage.ok_or(Reason::Incomplete(Issue::Proof))?;
    if stage.run != cut.run
        || stage.binding != cut.envelope.binding
        || stage.base != cut.base
        || stage.position != cut.envelope.position
        || stage.position <= stage.base
        || stage.cut_digest != digest
    {
        return Err(Reason::Incomplete(Issue::Proof));
    }
    if let Coverage::Incomplete(issue) = stage.coverage {
        return Err(Reason::Incomplete(issue));
    }
    if cut.base != facts.head.cursor {
        return Err(Reason::Stale);
    }
    // Final directory state alone cannot establish that the gap contained no
    // withdrawals. An outstanding ordered gap requires replay before a snapshot.
    if !facts.pending.is_empty() {
        return Err(Reason::Conflict);
    }
    Ok(())
}

fn recover(facts: &Facts, control: Control, proof: &Recovery) -> Result<Decision, Reason> {
    admit(facts, proof.active.binding, Some(control))?;
    if proof.person.0 != facts.head.binding.scope {
        return Err(Reason::Denied);
    }
    let fingerprint = digest::recovery(proof);
    if let Some(replay) = previous_control(facts, control, fingerprint)? {
        return Ok(replay);
    }
    let block = facts.blocks.get(&proof.person).ok_or(Reason::Stale)?;
    let person = facts
        .directory
        .people
        .get(&proof.person)
        .ok_or(Reason::Stale)?;
    // No ordering or identity continuity is assumed across a cutover.
    if facts.head.needs_cut
        || block.revision != proof.withdrawal
        || block.observed.binding != proof.active.binding
        || proof.active.position <= block.observed.position
        || proof.active.position > facts.head.cursor
        || person.activity != Activity::Active(proof.active)
    {
        return Err(Reason::Stale);
    }
    let plan = project(facts, facts.head.cursor, false)?;
    Ok(publish(
        facts,
        plan,
        None,
        Some((control, fingerprint)),
        Some(proof.person.clone()),
    ))
}

fn project(facts: &Facts, position: Position, replace: bool) -> Result<Projection, Reason> {
    bounded(&facts.directory)?;
    let revision = facts
        .head
        .revision
        .0
        .checked_add(1)
        .ok_or(Reason::Unavailable)?;
    Ok(Projection {
        directory: if replace {
            Directory::default()
        } else {
            facts.directory.clone()
        },
        withdrawals: std::collections::BTreeMap::new(),
        observed: Observation {
            binding: facts.head.binding,
            position,
        },
        revision: DirectoryRevision(revision),
        replaces_directory: replace,
    })
}

fn publish(
    facts: &Facts,
    plan: Projection,
    source: Option<Receipt>,
    control: Option<(Control, [u8; 32])>,
    lift: Option<PersonKey>,
) -> Decision {
    let report = Report {
        revision: plan.revision,
        counts: plan.counts(&facts.directory),
        unresolved: plan
            .directory
            .people
            .keys()
            .filter(|key| !facts.targets.contains_key(*key))
            .count(),
    };
    let next = Head {
        binding: facts.head.binding,
        cursor: plan.observed.position,
        revision: plan.revision,
        needs_cut: facts.head.needs_cut && !plan.replaces_directory,
    };
    Decision::Publish(Box::new(Publication {
        expected: facts.head,
        next,
        directory: plan.directory,
        withdrawals: plan.withdrawals,
        lift,
        source: source.map(|receipt| Receipt {
            outcome: Outcome::Published(report),
            ..receipt
        }),
        control: control.map(|(control, digest)| ControlReceipt {
            control,
            digest,
            report,
        }),
        report,
    }))
}
