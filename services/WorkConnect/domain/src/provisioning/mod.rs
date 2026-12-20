//! Pure enterprise directory reconciliation (ADR 0420).
//!
//! The writer supplies trusted facts under one fence. Decisions are plans, not
//! commit acknowledgements. Stable keys stand for permanent registry IDs; the
//! writer materializes new IDs only after duplicate detection. No plan grants
//! access, establishes an IAM association or confirms downstream enforcement.

pub mod administration;
mod authority;
mod digest;
mod directory;
mod projection;
mod reduce;
pub mod scim;
mod stream;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use uuid::Uuid;

pub use authority::{
    claim, Admin, AdminPrincipal, Authority, Binding, Claim, ConfigRevision, DirectoryRevision,
    Epoch, Head, Overlap, Scope, Selection, SourceKind,
};
pub use digest::export_fingerprint;
pub use directory::{
    Activity, Attributes, Cause, Directory, Edge, Entry, GroupKey, Key, Mutation, Observation,
    Person, PersonKey, ResourceOwner, ScimId, Snapshot, TargetEvidence, Withdrawal,
};
pub use reduce::admit;
pub use stream::{
    Control, ControlReceipt, Counts, Coverage, Cut, Delta, Envelope, Input, Issue, Lookup, Order,
    Outcome, Position, Reason, Receipt, Recovery, Report, Review, Stage,
};

/// Maximum operations in one atomic delta.
pub const MAX_CHANGES: usize = 256;
/// Maximum combined people, groups and direct edges in a materialized population.
pub const MAX_RECORDS: usize = 4096;
/// Maximum durable out-of-order deltas per binding epoch.
pub const MAX_PENDING: usize = 64;

/// Facts required for one reconciliation decision.
///
/// Load the complete bounded view and all pending
/// intervals, but only relevant permanent registry, block and receipt lookups.
/// Missing mandatory reads must fail at the writer, never default to absence.
pub struct Facts {
    /// Currently selected binding and publication fence.
    pub head: Head,
    /// Current authority rechecked independently of command data.
    pub authority: Authority,
    /// Confirmed view, never staging.
    pub directory: Directory,
    /// Latest outstanding organization blocks, retained across generations.
    pub blocks: BTreeMap<PersonKey, Withdrawal>,
    /// Currently confirmed IAM evidence for reporting only. Missing means unresolved.
    pub targets: BTreeMap<PersonKey, TargetEvidence>,
    /// Prior qualified targets retained even after unlinking.
    pub prior_targets: BTreeMap<PersonKey, TargetEvidence>,
    /// Provider-wide reservations for touched SCIM IDs, including deleted keys.
    pub registered: BTreeMap<ScimId, ResourceOwner>,
    /// All durable gaps indexed by proven predecessor, with final position as value.
    pub pending: BTreeMap<Position, Position>,
    /// Indexed retry lookups for the requested operation.
    pub lookup: Lookup,
    /// Run evidence, required on both finalization and confirmation.
    pub stage: Option<Stage>,
}

impl Facts {
    /// Start with an empty population and no prior receipts.
    #[must_use]
    pub fn new(head: Head, authority: Authority) -> Self {
        Self {
            head,
            authority,
            directory: Directory::default(),
            blocks: BTreeMap::new(),
            targets: BTreeMap::new(),
            prior_targets: BTreeMap::new(),
            registered: BTreeMap::new(),
            pending: BTreeMap::new(),
            lookup: Lookup::default(),
            stage: None,
        }
    }
}

/// Apply together or discard together. Append withdrawals and lift evidence
/// outside the replaceable view. Retain all older blocks unless explicitly lifted.
#[derive(Debug, Eq, PartialEq)]
pub struct Publication {
    /// Compare again at commit.
    pub expected: Head,
    /// Replacement head.
    pub next: Head,
    /// New authoritative view.
    pub directory: Directory,
    /// New tombstones only.
    pub withdrawals: BTreeMap<PersonKey, Withdrawal>,
    /// Sole organization block explicitly approved for removal, if any.
    pub lift: Option<PersonKey>,
    /// Insert or advance the original source receipt, removing its pending interval.
    pub source: Option<Receipt>,
    /// Independent control receipt for confirmation or recovery.
    pub control: Option<ControlReceipt>,
    /// Directory result to expose only after known commit.
    pub report: Report,
}

impl Publication {
    /// Durable intent identity for re-evaluating current eligibility after commit.
    #[must_use]
    pub const fn intent(&self) -> (Scope, DirectoryRevision) {
        (self.next.binding.scope, self.next.revision)
    }
}

/// Mutually exclusive writer actions. Only `Publish` changes the directory.
#[derive(Debug, Eq, PartialEq)]
pub enum Decision {
    /// No receipt or publication. Incomplete staging may resume separately.
    Rejected(Reason),
    /// Persist the original delta and request replay, or retain an immutable cut for review.
    Hold(Receipt),
    /// Bind the retry alias to the existing receipt without repeating any effects.
    Replay {
        /// Original result with current outcome.
        receipt: Receipt,
        /// Requested operation ID.
        alias: Uuid,
    },
    /// Previous administrator result, never permission to repeat the effect.
    ControlReplay(Report),
    /// Single atomic publication including its report and outbox intent.
    Publish(Box<Publication>),
}

/// Decide exactly one step. Drain the next eligible pending successor in a fresh
/// fenced step after commit, including after a restart. Never skip a gap on timeout.
pub fn decide(facts: &Facts, input: &Input) -> Decision {
    reduce::step(facts, input).unwrap_or_else(Decision::Rejected)
}
