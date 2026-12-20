//! Conditional edits to the current SCIM population. No transport or identity grants.

use super::{
    Activity, Attributes, Directory, DirectoryRevision, Edge, Entry, GroupKey, Key, Mutation,
    PersonKey, ScimId, Scope, MAX_CHANGES,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[cfg(test)]
mod tests;

/// Collection selected by the provisioning client.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Kind {
    /// A person in this directory.
    User,
    /// A set of direct user members.
    Group,
}

/// Mutable profile attributes. Identity is assigned separately by the writer.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub enum Record {
    /// A directory person. This record never creates a platform account.
    User {
        /// Tenant-unique login, compared without ASCII case.
        name: String,
        /// Descriptive user label.
        display: Option<String>,
        /// Source correlation only.
        external: Option<String>,
        /// Explicit source activity, independent of outstanding blocks.
        active: bool,
    },
    /// A group carries no permissions of its own.
    Group {
        /// Mutable group name.
        display: String,
        /// Source correlation only.
        external: Option<String>,
        /// Direct user resource IDs in this population.
        members: BTreeSet<Uuid>,
    },
}

/// Supported operations in a single atomic patch.
#[derive(Serialize)]
pub enum Change {
    /// Rename a user in place.
    Name(String),
    /// Replace the display label.
    Display(String),
    /// Set or remove source correlation.
    External(Option<String>),
    /// Record explicit status, at most once per patch.
    Active(bool),
    /// Add direct members.
    Add(BTreeSet<Uuid>),
    /// Remove an existing direct member.
    Remove(Uuid),
    /// Replace all direct members.
    Members(BTreeSet<Uuid>),
}

/// An edit against a known version and resource.
#[derive(Serialize)]
pub enum Edit {
    /// Replace mutable attributes.
    Replace(Record),
    /// Apply the ordered list atomically.
    Patch(Vec<Change>),
    /// Delete this directory record and its incident edges.
    Delete,
}

/// Logical mutation covered by one operation receipt.
#[derive(Serialize)]
pub enum Write {
    /// Allocate a new provider ID only after retry detection.
    Create(Record),
    /// Compare the current population revision before applying the edit.
    Modify {
        /// Expected collection.
        kind: Kind,
        /// Existing server-issued identity.
        id: Uuid,
        /// Version from the resource's last observed `ETag`.
        expected: DirectoryRevision,
        /// Requested change.
        edit: Edit,
    },
}

impl Write {
    /// Collection whose representation will be returned.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        match self {
            Self::Create(value) => value.kind(),
            Self::Modify { kind, .. } => *kind,
        }
    }

    /// Stable retry identity, independent of the random ID allocated on creation.
    ///
    /// # Errors
    /// Fails closed if a submitted edit cannot be serialized.
    pub fn fingerprint(&self) -> Result<String, Problem> {
        let body = serde_json::to_string(self).map_err(|_| Problem::Invalid)?;
        Ok(crate::digest(&body))
    }
}

/// The caller's operation, independent of the authenticated binding.
pub enum Request {
    /// Read one scoped resource.
    Read(Kind, Uuid),
    /// Apply or acknowledge a logical write identified by its retry key.
    Write(Uuid, Write),
}

/// A repeated request returns the committed identity and current representation,
/// or indicates that the resource has since been deleted.
pub struct Reply {
    /// Immutable provider ID.
    pub id: Uuid,
    /// Authoritative population revision.
    pub revision: DirectoryRevision,
    /// Current view, absent after deletion.
    pub record: Option<Record>,
    /// True only for a newly committed creation.
    pub created: bool,
}

/// Closed outcomes safe to present without the request payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The workload cannot use the binding.
    Denied,
    /// The requested change cannot be applied as a whole.
    Invalid,
    /// The resource is absent in this scope.
    Missing,
    /// A uniqueness or operation constraint failed.
    Conflict,
    /// A newer revision must be fetched.
    Stale,
    /// The writer cannot attest a committed result.
    Unavailable,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Label {
    name: Option<String>,
    display: Option<String>,
    external: Option<String>,
}

impl Label {
    fn read(value: &Attributes) -> Result<Self, Problem> {
        serde_json::from_slice(value.as_bytes()).map_err(|_| Problem::Unavailable)
    }

    fn validate(text: &str, login: bool) -> Result<(), Problem> {
        if text.is_empty()
            || text.len() > 512
            || text.trim() != text
            || text.chars().any(char::is_control)
            || (login && !text.is_ascii())
        {
            return Err(Problem::Invalid);
        }
        Ok(())
    }

    fn encode(&self) -> Result<Attributes, Problem> {
        if let Some(name) = &self.name {
            Self::validate(name, true)?;
        }
        for value in [&self.display, &self.external].into_iter().flatten() {
            Self::validate(value, false)?;
        }
        let bytes = serde_json::to_vec(self).map_err(|_| Problem::Invalid)?;
        Attributes::new(&bytes).ok_or(Problem::Invalid)
    }
}

/// Read a SCIM group label without materializing the group's members.
///
/// # Errors
/// Rejects malformed or incomplete persisted group attributes.
pub fn group_display(attributes: &Attributes) -> Result<String, Problem> {
    let display = Label::read(attributes)?
        .display
        .ok_or(Problem::Unavailable)?;
    Label::validate(&display, false).map_err(|_| Problem::Unavailable)?;
    Ok(display)
}

impl Record {
    /// The immutable collection to which these attributes belong.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        match self {
            Self::User { .. } => Kind::User,
            Self::Group { .. } => Kind::Group,
        }
    }

    fn patch(&mut self, changes: &[Change]) -> Result<(), Problem> {
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(Problem::Invalid);
        }
        let mut status_seen = false;
        for change in changes {
            match change {
                Change::Name(value) => Label::validate(value, true)?,
                Change::Display(value) | Change::External(Some(value)) => {
                    Label::validate(value, false)?;
                }
                _ => {}
            }
            match (&mut *self, change) {
                (Self::User { name, .. }, Change::Name(value)) => name.clone_from(value),
                (Self::User { display, .. }, Change::Display(value)) => {
                    *display = Some(value.clone());
                }
                (Self::User { active, .. }, Change::Active(value)) if !status_seen => {
                    status_seen = true;
                    *active = *value;
                }
                (Self::Group { display, .. }, Change::Display(value)) => display.clone_from(value),
                (Self::Group { members, .. }, Change::Members(value)) => members.clone_from(value),
                (Self::Group { members, .. }, Change::Add(value)) if !value.is_empty() => {
                    members.extend(value);
                    if members.len() >= MAX_CHANGES {
                        return Err(Problem::Invalid);
                    }
                }
                (Self::Group { members, .. }, Change::Remove(value)) => {
                    if !members.remove(value) {
                        return Err(Problem::Invalid);
                    }
                }
                (
                    Self::User { external, .. } | Self::Group { external, .. },
                    Change::External(value),
                ) => external.clone_from(value),
                _ => return Err(Problem::Invalid),
            }
        }
        Ok(())
    }
}

fn key(id: Uuid) -> Result<Key, Problem> {
    if id.is_nil() {
        return Err(Problem::Invalid);
    }
    ScimId::new(&id.to_string())
        .map(Key::Scim)
        .ok_or(Problem::Invalid)
}

fn member_id(person: &PersonKey, scope: Scope) -> Result<Uuid, Problem> {
    match &person.1 {
        Key::Scim(id) if person.0 == scope => {
            Uuid::parse_str(id.as_str()).map_err(|_| Problem::Unavailable)
        }
        _ => Err(Problem::Unavailable),
    }
}

/// A writer-fenced view. The service assigns UUIDs before creating any resource.
pub struct Collection<'a> {
    directory: &'a Directory,
    scope: Scope,
}

impl<'a> Collection<'a> {
    /// Restrict every lookup and validation to the authorized source namespace.
    #[must_use]
    pub const fn new(directory: &'a Directory, scope: Scope) -> Self {
        Self { directory, scope }
    }

    /// # Errors
    /// Refuses missing, foreign, malformed or incompletely observed records.
    pub fn get(&self, kind: Kind, id: Uuid) -> Result<Record, Problem> {
        let key = key(id)?;
        match kind {
            Kind::User => {
                let person = self
                    .directory
                    .people
                    .get(&PersonKey(self.scope, key))
                    .ok_or(Problem::Missing)?;
                let label = Label::read(&person.attributes)?;
                let active = match person.activity {
                    Activity::Inactive => false,
                    Activity::Active(_) => true,
                    Activity::Unknown => return Err(Problem::Unavailable),
                };
                Ok(Record::User {
                    name: label.name.ok_or(Problem::Unavailable)?,
                    display: label.display,
                    external: label.external,
                    active,
                })
            }
            Kind::Group => {
                let group = GroupKey(self.scope, key);
                let label =
                    Label::read(self.directory.groups.get(&group).ok_or(Problem::Missing)?)?;
                let members = self
                    .directory
                    .edges
                    .iter()
                    .filter(|edge| edge.0 == group)
                    .map(|edge| member_id(&edge.1, self.scope))
                    .collect::<Result<_, _>>()?;
                Ok(Record::Group {
                    display: label.display.ok_or(Problem::Unavailable)?,
                    external: label.external,
                    members,
                })
            }
        }
    }

    /// # Errors
    /// Refuses malformed attributes, duplicate names, reused IDs and unknown members.
    pub fn create(&self, id: Uuid, record: &Record) -> Result<Vec<Mutation>, Problem> {
        let k = key(id)?;
        if self
            .directory
            .people
            .contains_key(&PersonKey(self.scope, k.clone()))
            || self.directory.groups.contains_key(&GroupKey(self.scope, k))
        {
            return Err(Problem::Conflict);
        }
        self.write(id, record, None, true, &[])
    }

    /// # Errors
    /// Rejects any unknown resource, invalid path or unresolved member atomically.
    pub fn edit(&self, kind: Kind, id: Uuid, edit: &Edit) -> Result<Vec<Mutation>, Problem> {
        let previous = self.get(kind, id)?;
        let (next, status, patch): (_, _, &[Change]) = match edit {
            Edit::Delete => {
                return Ok(vec![match kind {
                    Kind::User => Mutation::DeletePerson(PersonKey(self.scope, key(id)?)),
                    Kind::Group => Mutation::DeleteGroup(GroupKey(self.scope, key(id)?)),
                }]);
            }
            Edit::Replace(record) if record.kind() == kind => (record.clone(), true, &[]),
            Edit::Replace(_) => return Err(Problem::Invalid),
            Edit::Patch(changes) => {
                let mut next = previous.clone();
                for change in changes {
                    if let Change::Add(members) | Change::Members(members) = change {
                        self.check_members(members)?;
                    }
                }
                next.patch(changes)?;
                (
                    next,
                    changes.iter().any(|c| matches!(c, Change::Active(_))),
                    changes,
                )
            }
        };
        self.write(id, &next, Some(&previous), status, patch)
    }

    fn check_logins(
        &self,
        person: &PersonKey,
        name: &str,
        patch: &[Change],
    ) -> Result<(), Problem> {
        // Every intermediate login must be unique. Check the other people
        // once even when the patch renames the same user several times.
        let mut requested = BTreeSet::from([name.to_ascii_lowercase()]);
        for change in patch {
            if let Change::Name(login) = change {
                requested.insert(login.to_ascii_lowercase());
            }
        }
        for (other, row) in &self.directory.people {
            if other == person || other.0 != person.0 {
                continue;
            }
            let login = Label::read(&row.attributes)?
                .name
                .ok_or(Problem::Unavailable)?;
            if requested.contains(&login.to_ascii_lowercase()) {
                return Err(Problem::Conflict);
            }
        }
        Ok(())
    }

    fn check_members(&self, members: &BTreeSet<Uuid>) -> Result<(), Problem> {
        if members.len() >= MAX_CHANGES {
            return Err(Problem::Invalid);
        }
        for &id in members {
            if !self
                .directory
                .people
                .contains_key(&PersonKey(self.scope, key(id)?))
            {
                return Err(Problem::Invalid);
            }
        }
        Ok(())
    }

    fn write(
        &self,
        id: Uuid,
        record: &Record,
        previous: Option<&Record>,
        status: bool,
        patch: &[Change],
    ) -> Result<Vec<Mutation>, Problem> {
        match record {
            Record::User {
                name,
                display,
                external,
                active,
            } => {
                let person = PersonKey(self.scope, key(id)?);
                let attributes = Label {
                    name: Some(name.clone()),
                    display: display.clone(),
                    external: external.clone(),
                }
                .encode()?;
                self.check_logins(&person, name, patch)?;
                Ok(vec![Mutation::Person(
                    person,
                    Entry {
                        attributes,
                        active: status.then_some(*active),
                    },
                )])
            }
            Record::Group {
                display,
                external,
                members,
            } => {
                self.check_members(members)?;
                let group = GroupKey(self.scope, key(id)?);
                let attributes = Label {
                    name: None,
                    display: Some(display.clone()),
                    external: external.clone(),
                }
                .encode()?;
                let mut changes = vec![Mutation::Group(group.clone(), attributes)];
                let empty = BTreeSet::new();
                let before = match previous {
                    Some(Record::Group { members, .. }) => members,
                    _ => &empty,
                };
                for &id in before.difference(members) {
                    changes.push(Mutation::Remove(Edge(
                        group.clone(),
                        PersonKey(self.scope, key(id)?),
                    )));
                }
                for &id in members.difference(before) {
                    changes.push(Mutation::Add(Edge(
                        group.clone(),
                        PersonKey(self.scope, key(id)?),
                    )));
                }
                if changes.len() > MAX_CHANGES {
                    return Err(Problem::Invalid);
                }
                Ok(changes)
            }
        }
    }
}
