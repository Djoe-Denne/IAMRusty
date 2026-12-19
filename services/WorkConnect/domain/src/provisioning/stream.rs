use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Admin, Binding, DirectoryRevision, Mutation, Observation, PersonKey, Snapshot};

/// Proven source order in a single binding epoch; zero is the initial cursor.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Position(pub u64);

/// Authorized operation identity, independent of local allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Binding the producer used.
    pub binding: Binding,
    /// Retry identity within this epoch.
    pub operation: Uuid,
    /// Final position of this change.
    pub position: Position,
}

/// One atomic ordered change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    /// Producer and retry evidence.
    pub envelope: Envelope,
    /// `None` means no sufficient proof of order.
    pub predecessor: Option<Position>,
    /// Operations in source order.
    pub changes: Vec<Mutation>,
}

/// Non-sensitive reason why a change is not publishable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Issue {
    /// Interrupted, failed or truncated reads.
    Interrupted,
    /// Scope or visibility changed.
    Visibility,
    /// Coverage or page continuity was not proven.
    Pages,
    /// Missing or inconsistent run evidence.
    Proof,
    /// Referenced resource is missing.
    Missing,
    /// Ambiguous reference or duplicate record.
    Ambiguous,
    /// Unsupported nested membership.
    Nested,
}

/// Writer verification of the full staged run, never just the last page.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Coverage {
    /// Consistent cut, all reads and sets complete, stable visibility, valid final order.
    Complete,
    /// Keep staging and progress only.
    Incomplete(Issue),
}

/// Immutable staged run evidence loaded by the writer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    /// Fixed source, epoch, scope and configuration.
    pub binding: Binding,
    /// Staging generation.
    pub run: Uuid,
    /// Cursor at scan start.
    pub base: Position,
    /// Proven final position.
    pub position: Position,
    /// Result of validating the entire staged generation.
    pub coverage: Coverage,
    /// Canonical contents of the cut that this evidence covers.
    pub(super) cut_digest: [u8; 32],
}

impl Stage {
    /// Bind the reader's coverage result to the exact staged cut.
    ///
    /// The caller must establish the coverage result independently of this digest.
    #[must_use]
    pub fn from_cut(cut: &Cut, coverage: Coverage) -> Self {
        Self {
            binding: cut.envelope.binding,
            run: cut.run,
            base: cut.base,
            position: cut.envelope.position,
            coverage,
            cut_digest: super::digest::cut(cut),
        }
    }
}

/// Finalization of one staged generation. Pages are not deltas.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cut {
    /// Source and final position.
    pub envelope: Envelope,
    /// Exact staged generation.
    pub run: Uuid,
    /// Original base cursor.
    pub base: Position,
    /// Canonical sets loaded from that run.
    pub snapshot: Snapshot,
}

/// Independent identity for an administrator action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Control {
    /// Control retry key, separate from source operations.
    pub id: Uuid,
    /// Administrator evidence to recheck.
    pub admin: Admin,
}

/// Exact empty-cut candidate shown for confirmation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Review {
    /// Stored canonical digest of the candidate, including its run and base.
    pub digest: [u8; 32],
    /// Directory version that would be replaced.
    pub revision: DirectoryRevision,
}

/// Explicit request to lift one exact withdrawal against current evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recovery {
    /// Same permanent person key as the block.
    pub person: PersonKey,
    /// Latest block known to the approver.
    pub withdrawal: DirectoryRevision,
    /// Specific active observation approved.
    pub active: Observation,
}

/// Commands shared by both adapters and the transactional writer.
pub enum Input {
    /// Normal delivery or retry.
    Delta(Delta),
    /// Writer-only redrive of the original persisted gap, never an ordinary retry.
    Drain(Delta),
    /// Validate a staged replacement.
    FinishCut(Cut),
    /// Confirm only the exact pending generation.
    ConfirmCut(Control, Review, Cut),
    /// Re-evaluate one current block, not historical rights.
    ApproveRecovery(Control, Recovery),
}

/// Rejection with no authoritative effect or new source receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    /// Admission failed; no receipt disclosure.
    Denied,
    /// Superseded binding, publication or evidence.
    Stale,
    /// Inconsistent identity, order or content.
    Conflict,
    /// A delta could not be resolved atomically.
    Invalid(Issue),
    /// A scan cannot establish coverage; retain progress separately.
    Incomplete(Issue),
    /// Insufficient capacity or exhausted revision. Nothing was acknowledged.
    Unavailable,
}

/// Change counts for a directory publication, never enforcement confirmation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    /// Added, changed or removed persons.
    pub people: usize,
    /// Added, changed or removed groups.
    pub groups: usize,
    /// Direct edge additions and removals.
    pub edges: usize,
    /// New organization block records.
    pub withdrawals: usize,
}

/// Return to callers only after the writer confirms commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Unique publication version for this population.
    pub revision: DirectoryRevision,
    /// Bounded change counts.
    pub counts: Counts,
    /// People without current confirmed IAM evidence. Not a failed directory read.
    pub unresolved: usize,
}

/// Source receipt state, distinct from downstream delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    /// Retain the delta and request predecessor replay.
    PendingGap,
    /// Retain the candidate and the exact head revision.
    PendingReview(DirectoryRevision),
    /// Prior candidate invalidated by a later publication.
    Superseded,
    /// Directory publication recorded once.
    Published(Report),
}

/// Ordering proof preserved with the original operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Order {
    /// Required predecessor.
    After(Position),
    /// Immutable run and base.
    Snapshot(Uuid, Position),
}

/// One logical source receipt per binding and position, including all aliases.
/// An unconfirmed snapshot candidate does not reserve the source position.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    /// First accepted operation identity.
    pub envelope: Envelope,
    /// Proven predecessor or run and base.
    pub order: Order,
    /// Internally computed semantic fingerprint.
    pub digest: [u8; 32],
    /// Current durable outcome.
    pub outcome: Outcome,
}

/// Committed administrator result, separate from any source position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlReceipt {
    /// Original authorized action.
    pub control: Control,
    /// Exact evidence and action fingerprint.
    pub digest: [u8; 32],
    /// Prior publication result, not a new approval.
    pub report: Report,
}

/// Indexed lookups by the writer in the admitted binding epoch.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Lookup {
    /// Receipt found by operation ID, including an alias.
    pub operation: Option<Receipt>,
    /// Receipt found by final position, independent of the operation ID.
    pub position: Option<Receipt>,
    /// Snapshot candidate found by operation ID, including an alias.
    pub review_operation: Option<Receipt>,
    /// Snapshot candidate found by position. Only used for snapshot operations.
    pub review_position: Option<Receipt>,
    /// Independent control lookup by action and control ID.
    pub control: Option<ControlReceipt>,
}
