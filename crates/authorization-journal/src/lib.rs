//! Writer-owned authorization facts. Queue events reference a whole mutation;
//! the writer remains the only source of projection and decision evidence.
#![forbid(unsafe_code)]

use rustycog::permission::{PrincipalPolicy, PrincipalRef};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

mod event;
mod ports;
pub use event::{event_position, JournalEvent};
pub use ports::{
    Cursor, Feed, Notice, OrganizationEvidence, OrganizationProof, Page, Phase, Projection,
    Question, Target, PAGE_SIZE,
};

#[cfg(feature = "writer")]
pub mod writer;

#[cfg(feature = "private-http")]
pub mod private;

#[cfg(feature = "redis-wake")]
pub mod wake;

#[cfg(test)]
mod tests;

/// Keep failures opaque: principals, event payloads and SQL stay out of logs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("authorization evidence is invalid")]
    Invalid,
    #[error("authorization evidence is unavailable")]
    Unavailable,
    #[error("authorization evidence is incomplete")]
    Gap,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Writer {
    Hive,
    Manifesto,
}

/// Replay, proof and acknowledgment must refer to the same deployment.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub store_id: String,
    pub model_id: Option<String>,
    pub principal: PrincipalPolicy,
}

impl Binding {
    /// # Errors
    /// Refuses unbound stores and invalid principal policies.
    pub fn validate(&self) -> Result<(), Error> {
        let valid = |id: &str| !id.is_empty() && id.len() <= 256 && id.trim() == id;
        if !valid(&self.store_id) || self.model_id.as_deref().is_some_and(|id| !valid(id)) {
            return Err(Error::Invalid);
        }
        PrincipalPolicy::new(
            self.principal.platform_issuer.clone(),
            self.principal.allow_historical_platform_issuer,
        )
        .map_err(|_| Error::Invalid)?;
        Ok(())
    }
}

/// All component effects are ordered by the owning project.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Root {
    Organization(Uuid),
    Project(Uuid),
}

impl Root {
    #[must_use]
    pub const fn id(self) -> Uuid {
        match self {
            Self::Organization(id) | Self::Project(id) => id,
        }
    }

    #[must_use]
    pub const fn writer(self) -> Writer {
        match self {
            Self::Organization(_) => Writer::Hive,
            Self::Project(_) => Writer::Manifesto,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    pub issuer: String,
    pub subject: Uuid,
}

impl Principal {
    /// # Errors
    /// Rejects an unattributed or invalid principal, including a nil subject.
    pub fn checked(&self) -> Result<PrincipalRef, Error> {
        if self.subject.is_nil() {
            return Err(Error::Invalid);
        }
        PrincipalRef::new(self.issuer.clone(), self.subject).map_err(|_| Error::Invalid)
    }
}

/// `Account` denotes an attested Manifesto platform account, never an
/// unqualified Hive identity or a fallback for an unknown issuer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    All,
    Principal(Principal),
    Account(Uuid),
}

impl Audience {
    fn valid_for(&self, root: Root) -> bool {
        match (self, root) {
            (Self::All, _) => true,
            (Self::Principal(p), Root::Organization(_)) => p.checked().is_ok(),
            (Self::Account(id), Root::Project(_)) => !id.is_nil(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Read,
    Write,
    Admin,
    Owner,
}

impl Level {
    /// # Errors
    /// Rejects an unrecognized persisted role.
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            "admin" => Ok(Self::Admin),
            "owner" => Ok(Self::Owner),
            _ => Err(Error::Invalid),
        }
    }

    /// True when this persisted level satisfies the requested platform action.
    #[must_use]
    pub const fn satisfies(self, action: rustycog::permission::Permission) -> bool {
        use rustycog::permission::Permission;
        match action {
            Permission::Read => true,
            Permission::Write => matches!(self, Self::Write | Self::Admin | Self::Owner),
            Permission::Admin => matches!(self, Self::Admin | Self::Owner),
            Permission::Owner => matches!(self, Self::Owner),
        }
    }
}

/// Typed edges of the accepted model, relative to `Position::root`. The
/// generic component grant is a relation on the project, never a project read.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Grant {
    Organization {
        principal: Principal,
        level: Level,
    },
    Project {
        account: Uuid,
        level: Level,
    },
    Component {
        account: Uuid,
        component: Option<Uuid>,
        edit: bool,
    },
    OrganizationParent(Uuid),
    OrganizationViewers(Uuid),
    ComponentParent(Uuid),
    Public,
}

impl Grant {
    fn valid_for(&self, root: Root, audience: &Audience) -> bool {
        match (self, root) {
            (Self::Organization { principal, .. }, Root::Organization(_)) => {
                principal.checked().is_ok()
                    && (*audience == Audience::All
                        || matches!(audience, Audience::Principal(p) if p == principal))
            }
            (Self::Project { account, .. } | Self::Component { account, .. }, Root::Project(_)) => {
                !account.is_nil()
                    && !matches!(self, Self::Component { component: Some(id), .. } if id.is_nil())
                    && (*audience == Audience::All || *audience == Audience::Account(*account))
            }
            (
                Self::OrganizationParent(id)
                | Self::OrganizationViewers(id)
                | Self::ComponentParent(id),
                Root::Project(_),
            ) => !id.is_nil() && *audience == Audience::All,
            (Self::Public, Root::Project(_)) => *audience == Audience::All,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    pub removed: Vec<Grant>,
    pub added: Vec<Grant>,
}

impl Delta {
    /// Diff after collapsing SQL grants onto effective model edges. Two SQL
    /// roles can justify the same tuple; removing one must retain the other.
    #[must_use]
    pub fn between(before: &BTreeSet<Grant>, after: &BTreeSet<Grant>) -> Self {
        Self {
            removed: before.difference(after).cloned().collect(),
            added: after.difference(before).cloned().collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub stream: Uuid,
    pub root: Root,
    pub generation: i64,
    pub mutation: Uuid,
}

impl Position {
    #[must_use]
    pub const fn valid(self) -> bool {
        !self.stream.is_nil()
            && !self.root.id().is_nil()
            && self.generation > 0
            && !self.mutation.is_nil()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub position: Position,
    pub audience: Audience,
    pub events: Vec<Uuid>,
    pub delta: Delta,
}

impl Entry {
    /// # Errors
    /// Rejects an unbound mutation, foreign authority or ambiguous effects.
    pub fn validate(&self) -> Result<(), Error> {
        let root = self.position.root;
        if !self.position.valid()
            || !self.audience.valid_for(root)
            || self.events.is_empty()
            || self.events.iter().any(Uuid::is_nil)
            || self.events.iter().collect::<BTreeSet<_>>().len() != self.events.len()
        {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        for grant in self.delta.removed.iter().chain(&self.delta.added) {
            if !grant.valid_for(root, &self.audience) || !seen.insert(grant) {
                return Err(Error::Invalid);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    pub committed: i64,
    pub projected: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Advance {
    Next,
    Duplicate,
}

impl Head {
    /// The caller must additionally match the immutable mutation identity.
    ///
    /// # Errors
    /// Refuses gaps, invalid counters and positions beyond the writer.
    pub const fn advance(self, generation: i64) -> Result<Advance, Error> {
        if self.projected < 0
            || self.projected > self.committed
            || generation < 1
            || generation > self.committed
        {
            return Err(Error::Invalid);
        }
        if generation <= self.projected {
            Ok(Advance::Duplicate)
        } else if generation - self.projected == 1 {
            Ok(Advance::Next)
        } else {
            Err(Error::Gap)
        }
    }
}
