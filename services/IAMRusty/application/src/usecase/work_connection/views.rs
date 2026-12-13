use iam_configuration::WorkProtocol;
use iam_domain::entity::work_connection::{view::ConnectionSummary, Audit, Fact, TestOutcome};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct RegistrationChoice {
    pub registration_id: Uuid,
    pub protocol: WorkProtocol,
    pub default_version: u64,
    pub configuration_versions: Vec<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct WorkConnectionList {
    pub registrations: Vec<RegistrationChoice>,
    pub connections: Vec<ConnectionSummary>,
}

/// Operation results are deliberately narrower than IAM's private audit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Committed {
    pub connection_id: Uuid,
    pub operation_id: Uuid,
    pub version: u64,
    pub revision: u64,
    pub generation: u64,
    pub at: i64,
    #[serde(flatten)]
    pub fact: WorkConnectionFact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "fact", rename_all = "snake_case")]
pub enum WorkConnectionFact {
    Created,
    Drafted,
    TestStarted { test_id: Uuid, expires_at: i64 },
    TestFinished { outcome: TestOutcome },
    Enabled,
    Suspended,
    Revoked,
    RolledBack,
}

impl From<Audit> for Committed {
    fn from(audit: Audit) -> Self {
        use WorkConnectionFact as Event;
        let fact = match audit.fact {
            Fact::Created => Event::Created,
            Fact::Drafted => Event::Drafted,
            Fact::TestStarted {
                test_id,
                expires_at,
            } => Event::TestStarted {
                test_id,
                expires_at,
            },
            Fact::TestFinished(outcome) => Event::TestFinished { outcome },
            Fact::Enabled => Event::Enabled,
            Fact::Suspended => Event::Suspended,
            Fact::Revoked => Event::Revoked,
            Fact::RolledBack { .. } => Event::RolledBack,
        };
        Self {
            connection_id: audit.connection_id,
            operation_id: audit.operation_id,
            version: audit.version,
            revision: audit.revision,
            generation: audit.generation,
            at: audit.at,
            fact,
        }
    }
}
