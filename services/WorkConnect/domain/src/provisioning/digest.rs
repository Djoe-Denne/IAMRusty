//! Versioned, length-framed semantic fingerprints. Operation aliases and local
//! allocations are deliberately not part of the change.

use sha2::{Digest, Sha256};

use super::{
    Binding, Cut, Delta, Edge, Entry, Envelope, Key, Mutation, Position, Recovery, Review, Scope,
    Snapshot, SourceKind,
};

struct Canonical(Sha256);

impl Canonical {
    fn new(tag: u8, binding: Binding, position: Position) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"work-connect/provisioning/v1");
        hash.update([tag]);
        let mut result = Self(hash);
        result.scope(binding.scope);
        result.0.update([match binding.kind {
            SourceKind::Ldap => 1,
            SourceKind::Ad => 2,
            SourceKind::Scim => 3,
        }]);
        result.0.update(binding.fingerprint);
        result.0.update(binding.epoch.0.to_be_bytes());
        result.0.update(binding.config.0.to_be_bytes());
        result.0.update(position.0.to_be_bytes());
        result
    }

    fn scope(&mut self, scope: Scope) {
        self.0.update(scope.organization.as_bytes());
        self.0.update(scope.population.as_bytes());
        self.0.update(scope.source.as_bytes());
    }

    fn length(&mut self, len: usize) {
        self.0.update((len as u64).to_be_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.length(bytes.len());
        self.0.update(bytes);
    }

    fn key(&mut self, scope: Scope, key: &Key) {
        self.scope(scope);
        match key {
            Key::Ldap(uuid) => {
                self.0.update([1]);
                self.0.update(uuid.as_bytes());
            }
            Key::Ad(guid) => {
                self.0.update([2]);
                self.0.update(guid.as_bytes());
            }
            Key::Scim(id) => {
                self.0.update([3]);
                self.bytes(id.as_str().as_bytes());
            }
        }
    }

    fn entry(&mut self, entry: &Entry) {
        self.bytes(entry.attributes.as_bytes());
        self.0.update([match entry.active {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        }]);
    }

    fn edge(&mut self, Edge(group, person): &Edge) {
        self.key(group.0, &group.1);
        self.key(person.0, &person.1);
    }

    fn mutation(&mut self, change: &Mutation) {
        match change {
            Mutation::Person(key, entry) => {
                self.0.update([1]);
                self.key(key.0, &key.1);
                self.entry(entry);
            }
            Mutation::Status(key, active) => {
                self.0.update([2, u8::from(*active)]);
                self.key(key.0, &key.1);
            }
            Mutation::Group(key, attributes) => {
                self.0.update([3]);
                self.key(key.0, &key.1);
                self.bytes(attributes.as_bytes());
            }
            Mutation::DeletePerson(key) => {
                self.0.update([4]);
                self.key(key.0, &key.1);
            }
            Mutation::DeleteGroup(key) => {
                self.0.update([5]);
                self.key(key.0, &key.1);
            }
            Mutation::Add(edge) | Mutation::Remove(edge) => {
                self.0.update([if matches!(change, Mutation::Add(_)) {
                    6
                } else {
                    7
                }]);
                self.edge(edge);
            }
            Mutation::Unresolved(issue) => self.0.update([8, *issue as u8]),
        }
    }
}

pub(super) fn delta(delta: &Delta, predecessor: Position) -> [u8; 32] {
    let mut hash = Canonical::new(1, delta.envelope.binding, delta.envelope.position);
    hash.0.update(predecessor.0.to_be_bytes());
    hash.length(delta.changes.len());
    for change in &delta.changes {
        hash.mutation(change);
    }
    hash.0.finalize().into()
}

pub(super) fn cut(cut: &Cut) -> [u8; 32] {
    let mut hash = Canonical::new(2, cut.envelope.binding, cut.envelope.position);
    hash.0.update(cut.run.as_bytes());
    hash.0.update(cut.base.0.to_be_bytes());
    snapshot(&mut hash, &cut.snapshot);
    hash.0.finalize().into()
}

/// Fingerprint of the normalized export at the position sealed by its producer.
///
/// The verifier must obtain the expected value independently of the directory
/// bind used to read the snapshot. This does not establish source completeness
/// or authority by itself.
#[must_use]
pub fn export_fingerprint(binding: Binding, position: Position, data: &Snapshot) -> [u8; 32] {
    let mut hash = Canonical::new(5, binding, position);
    snapshot(&mut hash, data);
    hash.0.finalize().into()
}

fn snapshot(hash: &mut Canonical, data: &Snapshot) {
    hash.length(data.people.len());
    for (key, entry) in &data.people {
        hash.key(key.0, &key.1);
        hash.entry(entry);
    }
    hash.length(data.groups.len());
    for (key, attributes) in &data.groups {
        hash.key(key.0, &key.1);
        hash.bytes(attributes.as_bytes());
    }
    hash.length(data.edges.len());
    for edge in &data.edges {
        hash.edge(edge);
    }
}

pub(super) fn confirmation(envelope: Envelope, review: Review) -> [u8; 32] {
    let mut hash = Canonical::new(3, envelope.binding, envelope.position);
    hash.0.update(review.digest);
    hash.0.update(review.revision.0.to_be_bytes());
    hash.0.finalize().into()
}

pub(super) fn recovery(recovery: &Recovery) -> [u8; 32] {
    let mut hash = Canonical::new(4, recovery.active.binding, recovery.active.position);
    hash.key(recovery.person.0, &recovery.person.1);
    hash.0.update(recovery.withdrawal.0.to_be_bytes());
    hash.0.finalize().into()
}
