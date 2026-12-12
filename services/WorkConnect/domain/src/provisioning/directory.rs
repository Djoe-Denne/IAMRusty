use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use uuid::Uuid;

use super::{Binding, DirectoryRevision, Issue, Position, Scope};

/// Opaque, case-sensitive provider resource ID, never a client correlation field.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ScimId(Box<str>);

impl ScimId {
    /// Validate the normalized provider ID before allocating it.
    pub fn new(id: &str) -> Option<Self> {
        (id.len() <= 256 && !id.trim().is_empty() && !id.chars().any(char::is_control))
            .then(|| Self(id.into()))
    }

    /// Exact provider ID for the permanent registry.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ScimId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ScimId(..)")
    }
}

/// Canonical immutable key; binary UUIDs have already been normalized by the adapter.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Key {
    /// LDAP entry UUID.
    Ldap(Uuid),
    /// AD object GUID.
    Ad(Uuid),
    /// Provider-issued SCIM resource identity.
    Scim(ScimId),
}

/// Permanent person registry key. The writer resolves or allocates its local ID once.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PersonKey(pub Scope, pub Key);

/// Permanent group registry key, distinct from person identity.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct GroupKey(pub Scope, pub Key);

/// Owner of a provider-wide resource ID, including retired records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResourceOwner {
    /// Reserved for one scoped person.
    Person(Scope),
    /// Reserved for one scoped group.
    Group(Scope),
}

/// Direct membership only. There is no group-as-member or account endpoint.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Edge(pub GroupKey, pub PersonKey);

/// Bounded canonical mutable profile data. Never consulted for identity or access.
#[derive(Clone, Eq, PartialEq)]
pub struct Attributes(Box<[u8]>);

impl Attributes {
    /// Accept at most 4 KiB of normalized profile data per record.
    pub fn new(bytes: &[u8]) -> Option<Self> {
        (bytes.len() <= 4096).then(|| Self(bytes.into()))
    }

    /// Canonical profile data for persistence.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Attributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Attributes(..)")
    }
}

/// Normalized person observation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// Mutable profile, independent of status.
    pub attributes: Attributes,
    /// `None` is omission, not evidence of activity.
    pub active: Option<bool>,
}

/// Exact authoritative evidence, not an arrival timestamp.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Authority under which this was established.
    pub binding: Binding,
    /// Proven position within that authority.
    pub position: Position,
}

/// Observed activity is independent of the organization's block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Activity {
    /// No current status evidence.
    Unknown,
    /// Explicit active observation.
    Active(Observation),
    /// Explicit deactivation.
    Inactive,
}

/// Published directory entry. No account or association can be assigned here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Person {
    /// Last confirmed mutable data.
    pub attributes: Attributes,
    /// Last known status.
    pub activity: Activity,
}

/// Organization withdrawal cause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// Explicit negative status.
    Deactivated,
    /// Explicit removal.
    Deleted,
    /// Missing from a complete, current, authoritative cut.
    Absent,
}

/// Reference to immutable IAM evidence, never a bare subject UUID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TargetEvidence {
    /// Opaque reference to the exact issuer-qualified target and link.
    pub reference: Uuid,
    /// IAM association version at observation.
    pub association_revision: u64,
}

/// Append-only withdrawal evidence, retained separately from the directory view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Withdrawal {
    /// Reason for the organization block.
    pub cause: Cause,
    /// Source evidence for the withdrawal.
    pub observed: Observation,
    /// Local publication that installed this block.
    pub revision: DirectoryRevision,
    /// Qualified prior target when known, including after unlinking.
    pub prior_target: Option<TargetEvidence>,
}

/// Ordered delta operations. Never sort or deduplicate this sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mutation {
    /// Create or update a person by stable key.
    Person(PersonKey, Entry),
    /// Update only the explicit status of an existing person.
    Status(PersonKey, bool),
    /// Create or rename a group.
    Group(GroupKey, Attributes),
    /// Remove a person and incident edges.
    DeletePerson(PersonKey),
    /// Remove a group and its direct edges.
    DeleteGroup(GroupKey),
    /// Establish a direct edge.
    Add(Edge),
    /// Remove only this direct edge.
    Remove(Edge),
    /// Adapter could not resolve a reference unambiguously.
    Unresolved(Issue),
}

/// Complete staged sets. Duplicate or contradictory source records invalidate coverage.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    /// All persons, including inactive people.
    pub people: BTreeMap<PersonKey, Entry>,
    /// All groups.
    pub groups: BTreeMap<GroupKey, Attributes>,
    /// All direct memberships.
    pub edges: BTreeSet<Edge>,
}

/// Bounded published view supplied under the writer fence.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Directory {
    /// Confirmed people.
    pub people: BTreeMap<PersonKey, Person>,
    /// Confirmed groups.
    pub groups: BTreeMap<GroupKey, Attributes>,
    /// Confirmed direct edges.
    pub edges: BTreeSet<Edge>,
}
