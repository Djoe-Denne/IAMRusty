//! Private Hive capability. The transport authenticates the calling workload;
//! the organization and principal are supplied by Hive after admission.
use super::{
    apply_work_connection, get_work_connection, list_work_connections, manage_work_entry_reference,
    work_connection_receipt, Administration, Arc, CommandError, Committed, ConnectionDetail,
    EntryReferenceChange, EntryReferenceResult, GenericCommandService, Operation, PrincipalRef,
    Uuid, WorkConnectionChange as Change, WorkConnectionList, WorkConnectionTarget as Target,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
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

#[derive(Serialize)]
#[serde(untagged)]
pub enum WorkReply {
    List(WorkConnectionList),
    Detail(ConnectionDetail),
    Receipt(Committed),
    Reference {
        reference_id: Uuid,
        status: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        entry: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AdministrationError {
    Invalid,
    Forbidden,
    NotFound,
    Conflict,
    Unavailable,
}

impl From<CommandError> for AdministrationError {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::Validation { .. } => Self::Invalid,
            CommandError::Authentication { .. } => Self::Forbidden,
            CommandError::Business { code, .. } => match code.as_str() {
                "work_connection_not_found" | "work_entry_reference_not_found" => Self::NotFound,
                "work_connection_conflict" => Self::Conflict,
                _ => Self::Unavailable,
            },
            _ => Self::Unavailable,
        }
    }
}

/// Never put this capability on a public router.
#[derive(Clone)]
pub struct WorkAdministration(Arc<GenericCommandService>);

impl WorkAdministration {
    #[must_use]
    pub const fn new(commands: Arc<GenericCommandService>) -> Self {
        Self(commands)
    }

    /// # Errors
    /// Returns only the closed administration error vocabulary.
    pub async fn execute(
        &self,
        organization_id: Uuid,
        actor: &PrincipalRef,
        correlation_id: Uuid,
        request: WorkRequest,
    ) -> Result<WorkReply, AdministrationError> {
        if correlation_id.is_nil()
            || organization_id.is_nil()
            || actor.subject.is_nil()
            || actor.validate().is_err()
        {
            return Err(AdministrationError::Invalid);
        }
        let auth = Administration::Current {
            organization_id,
            principal: actor,
        };
        let service = self.0.as_ref();
        match request {
            WorkRequest::List => Ok(WorkReply::List(
                list_work_connections(service, auth, organization_id).await?,
            )),
            WorkRequest::Get { connection_id } => Ok(WorkReply::Detail(
                get_work_connection(service, auth, organization_id, connection_id).await?,
            )),
            WorkRequest::Receipt { operation_id } => Ok(WorkReply::Receipt(
                work_connection_receipt(service, auth, organization_id, operation_id).await?,
            )),
            WorkRequest::IssueReference {
                reference_id,
                expires_at,
            } => {
                self.reference(
                    auth,
                    organization_id,
                    reference_id,
                    EntryReferenceChange::Issue { expires_at },
                )
                .await
            }
            WorkRequest::RevokeReference { reference_id } => {
                self.reference(
                    auth,
                    organization_id,
                    reference_id,
                    EntryReferenceChange::Revoke,
                )
                .await
            }
            WorkRequest::Create {
                operation_id,
                registration_id,
                label,
            } => {
                let operation = Operation {
                    id: operation_id,
                    correlation_id,
                    expected_version: None,
                };
                Ok(WorkReply::Receipt(
                    apply_work_connection(
                        service,
                        auth,
                        organization_id,
                        Target::Registration(registration_id),
                        operation,
                        Change::Create { label },
                    )
                    .await?,
                ))
            }
            mutation => {
                let (target, operation, change) = mutation.into_change(correlation_id)?;
                Ok(WorkReply::Receipt(
                    apply_work_connection(
                        service,
                        auth,
                        organization_id,
                        target,
                        operation,
                        change,
                    )
                    .await?,
                ))
            }
        }
    }

    async fn reference(
        &self,
        auth: Administration<'_>,
        organization: Uuid,
        reference_id: Uuid,
        change: EntryReferenceChange,
    ) -> Result<WorkReply, AdministrationError> {
        let result =
            manage_work_entry_reference(&self.0, auth, organization, reference_id, change).await?;
        let (status, entry) = match result {
            EntryReferenceResult::Issued(entry) => ("issued", Some(entry)),
            EntryReferenceResult::AlreadyIssued => ("already_issued", None),
            EntryReferenceResult::Revoked => ("revoked", None),
        };
        Ok(WorkReply::Reference {
            reference_id,
            status,
            entry,
        })
    }
}

impl WorkRequest {
    fn into_change(
        self,
        correlation_id: Uuid,
    ) -> Result<(Target, Operation, Change), AdministrationError> {
        let (id, connection, version, change) = match self {
            Self::Draft {
                operation_id,
                connection_id,
                expected_version,
                label,
                configuration_version,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Draft {
                    label,
                    configuration_version,
                },
            ),
            Self::Test {
                operation_id,
                connection_id,
                expected_version,
                revision,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Test { revision },
            ),
            Self::Finish {
                operation_id,
                connection_id,
                expected_version,
                test_id,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Finish { test_id },
            ),
            Self::Enable {
                operation_id,
                connection_id,
                expected_version,
                revision,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Enable { revision },
            ),
            Self::Suspend {
                operation_id,
                connection_id,
                expected_version,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Suspend,
            ),
            Self::Revoke {
                operation_id,
                connection_id,
                expected_version,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Revoke,
            ),
            Self::Rollback {
                operation_id,
                connection_id,
                expected_version,
                revision,
            } => (
                operation_id,
                connection_id,
                expected_version,
                Change::Rollback { revision },
            ),
            _ => return Err(AdministrationError::Invalid),
        };
        if version == 0 || i64::try_from(version).is_err() {
            return Err(AdministrationError::Invalid);
        }
        Ok((
            Target::Connection(connection),
            Operation {
                id,
                correlation_id,
                expected_version: Some(version),
            },
            change,
        ))
    }
}
