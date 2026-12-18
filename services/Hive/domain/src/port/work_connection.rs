//! Hive-owned administration boundary. The actor always comes from the
//! admitted request; a connection, operation or reference ID grants no access.
use async_trait::async_trait;
use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkRequest {
    List,
    Get {
        connection_id: Uuid,
    },
    Receipt {
        operation_id: Uuid,
    },
    IssueReference {
        reference_id: Uuid,
        expires_at: i64,
    },
    RevokeReference {
        reference_id: Uuid,
    },
    Create {
        operation_id: Uuid,
        registration_id: Uuid,
        label: String,
    },
    Draft {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
        label: String,
        configuration_version: u64,
    },
    Test {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
        revision: u64,
    },
    Finish {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
        test_id: Uuid,
    },
    Enable {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
        revision: u64,
    },
    Suspend {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
    },
    Revoke {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
    },
    Rollback {
        operation_id: Uuid,
        connection_id: Uuid,
        expected_version: u64,
        revision: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistrationChoice {
    pub registration_id: Uuid,
    pub protocol: String,
    pub default_version: u64,
    pub configuration_versions: Vec<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub connection_id: Uuid,
    pub registration_id: Uuid,
    pub state: String,
    pub version: u64,
    pub generation: u64,
    pub revision: u64,
    pub label: String,
    pub configuration_version: u64,
    pub active_revision: Option<u64>,
    pub test_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration_versions: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<Revision>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub version: u64,
    pub revision: u64,
    pub generation: u64,
    pub configuration_version: u64,
    pub active_revision: Option<u64>,
    pub state: String,
    pub test_status: String,
    pub at: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "fact", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fact {
    Created,
    Drafted,
    TestStarted { test_id: Uuid, expires_at: i64 },
    TestFinished { outcome: TestOutcome },
    Enabled,
    Suspended,
    Revoked,
    RolledBack,
}

#[derive(Serialize, Deserialize)]
pub enum TestOutcome {
    Passed,
    Failed,
}

#[derive(Serialize, Deserialize)]
pub struct Receipt {
    pub connection_id: Uuid,
    pub operation_id: Uuid,
    pub version: u64,
    pub revision: u64,
    pub generation: u64,
    pub at: i64,
    #[serde(flatten)]
    pub fact: Fact,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reference {
    Issued { reference_id: Uuid, entry: String },
    AlreadyIssued { reference_id: Uuid },
    Revoked { reference_id: Uuid },
}

// Keep entry secrets out of Debug, errors, traces and command metadata.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkReply {
    List {
        registrations: Vec<RegistrationChoice>,
        connections: Vec<Connection>,
    },
    Detail(Connection),
    Receipt(Receipt),
    Reference(Reference),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WorkError {
    Invalid,
    Forbidden,
    NotFound,
    Conflict,
    Unavailable,
}

#[async_trait]
pub trait IamWorkConnectionClient: Send + Sync {
    async fn dispatch(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        correlation_id: Uuid,
        request: &WorkRequest,
    ) -> Result<WorkReply, WorkError>;
}
