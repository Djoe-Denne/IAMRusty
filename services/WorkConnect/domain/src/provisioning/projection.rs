//! Build a prospective view in isolation. No intermediate PATCH state escapes.

use std::collections::BTreeMap;

use super::{
    Activity, Cause, Counts, Delta, Directory, DirectoryRevision, Edge, Entry, Facts, GroupKey,
    Issue, Key, Mutation, Observation, Person, PersonKey, Reason, ResourceOwner, Scope, Snapshot,
    SourceKind, Withdrawal, MAX_RECORDS,
};

/// Check the permanent provider registry and all keys touched by this plan,
/// including entries deleted earlier in the same patch.
struct Registry<'a> {
    facts: &'a Facts,
    seen: BTreeMap<&'a Key, ResourceOwner>,
}

impl<'a> Registry<'a> {
    fn new(facts: &'a Facts) -> Result<Self, Reason> {
        let mut registry = Self {
            facts,
            seen: BTreeMap::new(),
        };
        for key in facts.directory.people.keys() {
            if registry.in_scope(key.0)? {
                registry.person(key)?;
            }
        }
        for key in facts.directory.groups.keys() {
            if registry.in_scope(key.0)? {
                registry.group(key)?;
            }
        }
        Ok(registry)
    }

    fn in_scope(&self, scope: Scope) -> Result<bool, Reason> {
        let current = self.facts.head.binding.scope;
        if scope == current {
            Ok(true)
        } else if self.facts.head.needs_cut
            && current.organization == scope.organization
            && current.population == scope.population
        {
            // A cutover can replace the prior generation, not infer its identities.
            Ok(false)
        } else {
            Err(Reason::Conflict)
        }
    }

    fn person(&mut self, key: &'a PersonKey) -> Result<(), Reason> {
        self.check(key.0, &key.1, ResourceOwner::Person(key.0))
    }

    fn group(&mut self, key: &'a GroupKey) -> Result<(), Reason> {
        self.check(key.0, &key.1, ResourceOwner::Group(key.0))
    }

    fn check(&mut self, scope: Scope, key: &'a Key, owner: ResourceOwner) -> Result<(), Reason> {
        let binding = self.facts.head.binding;
        if scope != binding.scope {
            return Err(Reason::Conflict);
        }
        match (binding.kind, key) {
            (SourceKind::Ldap, Key::Ldap(uuid)) | (SourceKind::Ad, Key::Ad(uuid))
                if !uuid.is_nil() => {}
            (SourceKind::Scim, Key::Scim(id))
                if self
                    .facts
                    .registered
                    .get(id)
                    .is_none_or(|prior| *prior == owner) => {}
            _ => return Err(Reason::Conflict),
        }
        if self
            .seen
            .insert(key, owner)
            .is_some_and(|prior| prior != owner)
        {
            return Err(Reason::Conflict);
        }
        Ok(())
    }

    fn endpoints(&mut self, edge: &'a Edge) -> Result<(), Reason> {
        self.group(&edge.0)?;
        self.person(&edge.1)
    }

    fn validate(&mut self, change: &'a Mutation) -> Result<(), Reason> {
        match change {
            Mutation::Person(key, _) | Mutation::Status(key, _) | Mutation::DeletePerson(key) => {
                self.person(key)
            }
            Mutation::Group(key, _) | Mutation::DeleteGroup(key) => self.group(key),
            Mutation::Add(edge) | Mutation::Remove(edge) => self.endpoints(edge),
            Mutation::Unresolved(issue) => Err(Reason::Invalid(*issue)),
        }
    }
}

// Check permanent identities now, but do not consult the older view for edge existence.
pub(super) fn validate_keys(facts: &Facts, delta: &Delta) -> Result<(), Reason> {
    let mut registry = Registry::new(facts)?;
    for change in &delta.changes {
        registry.validate(change)?;
    }
    Ok(())
}

fn resolved(edge: &Edge, view: &Directory) -> bool {
    view.groups.contains_key(&edge.0) && view.people.contains_key(&edge.1)
}

pub(super) struct Projection {
    pub directory: Directory,
    pub withdrawals: BTreeMap<PersonKey, Withdrawal>,
    pub observed: Observation,
    pub revision: DirectoryRevision,
    pub replaces_directory: bool,
}

impl Projection {
    pub fn delta(&mut self, facts: &Facts, delta: &Delta) -> Result<(), Reason> {
        for change in &delta.changes {
            match change {
                Mutation::Person(key, entry) => {
                    let old = self.directory.people.get(key).map(|p| p.activity);
                    self.upsert(facts, key, entry, old);
                }
                Mutation::Status(key, active) => {
                    let person = self
                        .directory
                        .people
                        .get_mut(key)
                        .ok_or(Reason::Invalid(Issue::Missing))?;
                    person.activity = if *active {
                        Activity::Active(self.observed)
                    } else {
                        Activity::Inactive
                    };
                    if !active {
                        self.withdraw(facts, key, Cause::Deactivated);
                    }
                }
                Mutation::Group(key, attributes) => {
                    self.directory
                        .groups
                        .insert(key.clone(), attributes.clone());
                }
                Mutation::DeletePerson(key) => {
                    self.directory.people.remove(key);
                    self.directory.edges.retain(|edge| &edge.1 != key);
                    self.withdraw(facts, key, Cause::Deleted);
                }
                Mutation::DeleteGroup(key) => {
                    self.directory.groups.remove(key);
                    self.directory.edges.retain(|edge| &edge.0 != key);
                }
                Mutation::Add(edge) | Mutation::Remove(edge) => {
                    if !resolved(edge, &self.directory) {
                        return Err(Reason::Invalid(Issue::Missing));
                    }
                    if matches!(change, Mutation::Add(_)) {
                        self.directory.edges.insert(edge.clone());
                    } else {
                        self.directory.edges.remove(edge);
                    }
                }
                Mutation::Unresolved(issue) => return Err(Reason::Invalid(*issue)),
            }
        }
        bounded(&self.directory)
    }

    pub fn replace(&mut self, facts: &Facts, data: &Snapshot) -> Result<(), Reason> {
        let mut registry = Registry::new(facts)?;
        for (key, entry) in &data.people {
            registry.person(key)?;
            let old = facts.directory.people.get(key).map(|p| p.activity);
            self.upsert(facts, key, entry, old);
        }
        for (key, attributes) in &data.groups {
            registry.group(key)?;
            self.directory
                .groups
                .insert(key.clone(), attributes.clone());
        }
        for edge in &data.edges {
            registry.endpoints(edge)?;
            if !resolved(edge, &self.directory) {
                return Err(Reason::Incomplete(Issue::Missing));
            }
            self.directory.edges.insert(edge.clone());
        }
        for key in facts.directory.people.keys() {
            if key.0 == self.observed.binding.scope && !data.people.contains_key(key) {
                self.withdraw(facts, key, Cause::Absent);
            }
        }
        Ok(())
    }

    fn upsert(&mut self, facts: &Facts, key: &PersonKey, entry: &Entry, old: Option<Activity>) {
        let activity = match entry.active {
            Some(false) => {
                self.withdraw(facts, key, Cause::Deactivated);
                Activity::Inactive
            }
            Some(true) => Activity::Active(self.observed),
            None if facts.head.needs_cut => Activity::Unknown,
            None => old.unwrap_or(Activity::Unknown),
        };
        self.directory.people.insert(
            key.clone(),
            Person {
                attributes: entry.attributes.clone(),
                activity,
            },
        );
    }

    fn withdraw(&mut self, facts: &Facts, key: &PersonKey, cause: Cause) {
        let prior_target = facts
            .targets
            .get(key)
            .or_else(|| facts.prior_targets.get(key))
            .copied()
            .or_else(|| facts.blocks.get(key).and_then(|block| block.prior_target));
        self.withdrawals.insert(
            key.clone(),
            Withdrawal {
                cause,
                observed: self.observed,
                revision: self.revision,
                prior_target,
            },
        );
    }

    pub fn counts(&self, before: &Directory) -> Counts {
        Counts {
            people: changed(&before.people, &self.directory.people),
            groups: changed(&before.groups, &self.directory.groups),
            edges: before
                .edges
                .symmetric_difference(&self.directory.edges)
                .count(),
            withdrawals: self.withdrawals.len(),
        }
    }
}

fn changed<K: Ord, V: Eq>(before: &BTreeMap<K, V>, after: &BTreeMap<K, V>) -> usize {
    let updated = after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .count();
    updated + before.keys().filter(|k| !after.contains_key(*k)).count()
}

pub(super) fn bounded(view: &Directory) -> Result<(), Reason> {
    if view.people.len() + view.groups.len() + view.edges.len() > MAX_RECORDS {
        return Err(Reason::Unavailable);
    }
    Ok(())
}
