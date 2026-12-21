use crate::{Audience, Entry, Error, Head, Level, Position, Principal, Root, Writer};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A single request can never ask a writer for an unbounded replay.
pub const PAGE_SIZE: usize = 64;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub stream: Uuid,
    pub offset: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Committed,
    Projected,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    pub cursor: i64,
    pub position: Position,
    pub audience: Audience,
    pub phase: Phase,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// The stream head from the same writer snapshot as the records.
    pub through: Cursor,
    pub notices: Vec<Notice>,
}

impl Page {
    /// Return the last *consumed* position; the head can be several pages away.
    ///
    /// # Errors
    /// Rejects resets, holes, oversize pages and mixed authority.
    pub fn validate(&self, writer: Writer, mut after: Cursor) -> Result<Cursor, Error> {
        if after.stream.is_nil()
            || self.through.stream != after.stream
            || after.offset < 0
            || self.through.offset < after.offset
            || self.notices.len() > PAGE_SIZE
            || (self.notices.is_empty() && after != self.through)
        {
            return Err(Error::Gap);
        }
        for notice in &self.notices {
            let position = notice.position;
            if !position.valid()
                || position.stream != after.stream
                || position.root.writer() != writer
                || !notice.audience.valid_for(position.root)
                || after.offset.checked_add(1) != Some(notice.cursor)
                || notice.cursor > self.through.offset
            {
                return Err(Error::Gap);
            }
            after.offset = notice.cursor;
        }
        Ok(after)
    }
}

/// Read-only, authenticated cache-consumer capability. Redis only wakes the
/// reader; a notification can never supply an acknowledged position.
#[async_trait]
pub trait Feed: Send + Sync {
    async fn heartbeat(&self) -> Result<Cursor, Error>;
    async fn replay(&self, after: Cursor) -> Result<Page, Error>;
}

/// Private Sentinel-only capability. Acknowledge one whole unit at a time,
/// including duplicates after a lost response. No access to either writer DB.
#[async_trait]
pub trait Projection: Send + Sync {
    async fn entry(&self, root: Root, generation: i64) -> Result<Entry, Error>;
    async fn acknowledge(&self, position: Position) -> Result<(), Error>;
    /// Oldest unacknowledged unit per root, in stable root-ID order.
    async fn pending(&self, after: Option<Uuid>) -> Result<Vec<Position>, Error>;
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Organization(Uuid),
    Project(Uuid),
    Component(Uuid),
}

/// Evidence for the organization part of an exact operation. Authority for a
/// project or component is still evaluated by Manifesto, including independent
/// grants and the current directory decision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub target: Target,
    pub action: rustycog::permission::Permission,
    pub organization: Uuid,
    pub principal: Option<Principal>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OrganizationEvidence {
    pub question: Question,
    pub stream: Uuid,
    pub resource: Head,
    pub principal: Option<Head>,
    pub level: Option<Level>,
}

#[async_trait]
pub trait OrganizationProof: Send + Sync {
    async fn prove(&self, question: Question) -> Result<OrganizationEvidence, Error>;
}
