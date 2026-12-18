//! Allowlisted administration views. No provider data, actor identifiers,
//! Test references or admission capabilities belong in the catalogue or history.

use serde::Serialize;
use uuid::Uuid;

use super::{Evidence, Policy, State};

pub const HISTORY_LIMIT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Inactive,
    Enabled,
    Suspended,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    Untested,
    Pending,
    Verified,
    Failed,
    Expired,
}

#[derive(Debug, Serialize)]
pub struct ConnectionSummary {
    pub connection_id: Uuid,
    pub registration_id: Uuid,
    pub state: ConnectionState,
    pub version: u64,
    pub generation: u64,
    pub revision: u64,
    pub label: String,
    pub configuration_version: u64,
    pub active_revision: Option<u64>,
    pub test_status: TestStatus,
}

#[derive(Debug, Serialize)]
pub struct HistoryEntry {
    pub version: u64,
    pub revision: u64,
    pub generation: u64,
    pub configuration_version: u64,
    pub active_revision: Option<u64>,
    pub state: ConnectionState,
    pub test_status: TestStatus,
    pub at: i64,
}

#[derive(Debug, Serialize)]
pub struct ConnectionDetail {
    #[serde(flatten)]
    pub connection: ConnectionSummary,
    /// Currently approved choices for a new draft, independent of historical revisions.
    pub configuration_versions: Vec<u64>,
    /// Latest committed versions, oldest first, including the current head.
    pub history: Vec<HistoryEntry>,
}

impl Policy {
    const fn state_view(&self) -> ConnectionState {
        match self.state {
            State::Inactive => ConnectionState::Inactive,
            State::Enabled(_) => ConnectionState::Enabled,
            State::Suspended => ConnectionState::Suspended,
            State::Revoked => ConnectionState::Revoked,
        }
    }

    const fn test_status(&self, now: i64) -> TestStatus {
        match self.evidence {
            Evidence::Untested => TestStatus::Untested,
            Evidence::Failed => TestStatus::Failed,
            Evidence::Pending { expires_at, .. } if now < expires_at => TestStatus::Pending,
            Evidence::Verified { expires_at } if now < expires_at => TestStatus::Verified,
            Evidence::Pending { .. } | Evidence::Verified { .. } => TestStatus::Expired,
        }
    }

    #[must_use]
    pub fn summary(&self, writer_time: i64) -> ConnectionSummary {
        ConnectionSummary {
            connection_id: self.registration.connection_id,
            registration_id: self.registration.registration_id,
            state: self.state_view(),
            version: self.version,
            generation: self.generation,
            revision: self.revision(),
            label: self.candidate.label.clone(),
            configuration_version: self.candidate.configuration_version,
            active_revision: self.active().map(|active| active.revision.number),
            test_status: self.test_status(writer_time),
        }
    }

    #[must_use]
    pub fn history_entry(&self, at: i64) -> HistoryEntry {
        HistoryEntry {
            version: self.version,
            revision: self.revision(),
            generation: self.generation,
            configuration_version: self.candidate.configuration_version,
            active_revision: self.active().map(|active| active.revision.number),
            state: self.state_view(),
            test_status: self.test_status(at),
            at,
        }
    }
}
