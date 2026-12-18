//! Private, one-shot administration commands.
//!
//! Only an authenticated Hive adapter may supply the fresh administration decision. No command
//! accepts a serialized principal, catalogue entry or provider outcome.

pub mod administration;

use std::{fmt, sync::Arc};

use async_trait::async_trait;
use iam_domain::{
    entity::work_connection::{view::ConnectionDetail, Administration, Operation, Refusal},
    port::repository::work_connection::{Mutation, WriteError},
};
use rustycog::{
    command::{
        Command, CommandContext, CommandError, CommandErrorMapper, CommandHandler,
        GenericCommandService,
    },
    permission::PrincipalRef,
};
use uuid::Uuid;

use crate::usecase::work_connection::{
    Committed, EntryReferenceChange, EntryReferenceResult, VisibleWorkConnection,
    WorkConnectionList, WorkConnectionTarget, WorkConnectionUseCase,
};

/// Owned command data. The writer supplies the Test id, deadline, result
/// and historical activation; none can be credited from a caller's assertion.
pub enum WorkConnectionChange {
    Create {
        label: String,
    },
    Draft {
        label: String,
        configuration_version: u64,
    },
    Test {
        revision: u64,
    },
    Finish {
        test_id: Uuid,
    },
    Enable {
        revision: u64,
    },
    Suspend,
    Revoke,
    Rollback {
        revision: u64,
    },
}

impl WorkConnectionChange {
    fn mutation(&self) -> Mutation<'_> {
        match self {
            Self::Create { label } => Mutation::Create { label },
            Self::Draft {
                label,
                configuration_version,
            } => Mutation::Draft {
                label,
                configuration_version: *configuration_version,
            },
            Self::Test { revision } => Mutation::Test {
                revision: *revision,
            },
            Self::Finish { test_id } => Mutation::Finish { test_id: *test_id },
            Self::Enable { revision } => Mutation::Enable {
                revision: *revision,
            },
            Self::Suspend => Mutation::Suspend,
            Self::Revoke => Mutation::Revoke,
            Self::Rollback { revision } => Mutation::Rollback {
                revision: *revision,
            },
        }
    }
}

struct AuthorizedOrganization {
    principal: PrincipalRef,
    organization_id: Uuid,
}

impl AuthorizedOrganization {
    fn new(authorization: Administration<'_>, requested: Uuid) -> Result<Self, CommandError> {
        let Administration::Current {
            organization_id,
            principal,
        } = authorization
        else {
            return Err(forbidden());
        };
        if authorization.organization_id().map_err(|_| forbidden())? != requested {
            return Err(forbidden());
        }
        Ok(Self {
            principal: principal.clone(),
            organization_id,
        })
    }

    const fn authorization(&self) -> Administration<'_> {
        Administration::Current {
            organization_id: self.organization_id,
            principal: &self.principal,
        }
    }
}

pub(super) struct ManageEntryReference {
    scope: AuthorizedOrganization,
    reference: Uuid,
    change: EntryReferenceChange,
}

impl ManageEntryReference {
    pub(super) const KEY: &str = "manage_work_entry_reference";
}

impl fmt::Debug for ManageEntryReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManageEntryReference")
            .finish_non_exhaustive()
    }
}

impl Command for ManageEntryReference {
    type Result = EntryReferenceResult;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.reference
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.reference.is_nil() {
            return Err(invalid());
        }
        Ok(())
    }
}

/// # Errors
/// Rejects missing current organization authority, invalid requests and writer failures.
pub async fn manage_work_entry_reference(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    organization: Uuid,
    reference: Uuid,
    change: EntryReferenceChange,
) -> Result<EntryReferenceResult, CommandError> {
    let command = ManageEntryReference {
        scope: AuthorizedOrganization::new(authorization, organization)?,
        reference,
        change,
    };
    service.execute_once(command, CommandContext::new()).await
}

pub(super) struct DiscoverEntryConnections {
    request_id: Uuid,
    entry: String,
}

impl DiscoverEntryConnections {
    pub(super) const KEY: &str = "discover_work_entry_connections";
}

impl fmt::Debug for DiscoverEntryConnections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoverEntryConnections")
            .finish_non_exhaustive()
    }
}

impl Command for DiscoverEntryConnections {
    type Result = Vec<VisibleWorkConnection>;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.request_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

/// Discover the currently eligible choices for an opaque organization reference.
///
/// # Errors
/// Returns a dispatch or writer failure. An invalid reference returns no choices.
pub async fn discover_work_entry_connections(
    service: &GenericCommandService,
    entry: String,
) -> Result<Vec<VisibleWorkConnection>, CommandError> {
    service
        .execute_once(
            DiscoverEntryConnections {
                request_id: Uuid::new_v4(),
                entry,
            },
            CommandContext::new(),
        )
        .await
}

pub(super) struct ApplyWorkConnection {
    scope: AuthorizedOrganization,
    target: WorkConnectionTarget,
    operation: Operation,
    change: WorkConnectionChange,
}

impl ApplyWorkConnection {
    pub(super) const KEY: &str = "apply_work_connection";
}

impl fmt::Debug for ApplyWorkConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApplyWorkConnection")
            .finish_non_exhaustive()
    }
}

impl Command for ApplyWorkConnection {
    type Result = Committed;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.operation.id
    }

    fn validate(&self) -> Result<(), CommandError> {
        let (WorkConnectionTarget::Registration(id) | WorkConnectionTarget::Connection(id)) =
            self.target;
        if self.operation.correlation_id.is_nil() || self.operation.id.is_nil() || id.is_nil() {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(super) struct ReadWorkConnectionReceipt {
    scope: AuthorizedOrganization,
    operation_id: Uuid,
}

impl ReadWorkConnectionReceipt {
    pub(super) const KEY: &str = "read_work_connection_receipt";
}

impl fmt::Debug for ReadWorkConnectionReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadWorkConnectionReceipt")
            .finish_non_exhaustive()
    }
}

impl Command for ReadWorkConnectionReceipt {
    type Result = Committed;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.operation_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.operation_id.is_nil() {
            return Err(invalid());
        }
        Ok(())
    }
}

/// # Errors
/// Returns validation, policy, dispatch or writer failures. Resolve an
/// uncertain commit with a fresh authorized receipt read, not a retry loop.
pub async fn apply_work_connection(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    organization_id: Uuid,
    target: WorkConnectionTarget,
    operation: Operation,
    change: WorkConnectionChange,
) -> Result<Committed, CommandError> {
    let command = ApplyWorkConnection {
        scope: AuthorizedOrganization::new(authorization, organization_id)?,
        target,
        operation,
        change,
    };
    let context = CommandContext::new().with_request_id(operation.correlation_id.to_string());
    service.execute_once(command, context).await
}

/// # Errors
/// Rejects missing authority, invalid scope and unavailable writer reads.
pub async fn work_connection_receipt(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    organization_id: Uuid,
    operation_id: Uuid,
) -> Result<Committed, CommandError> {
    let command = ReadWorkConnectionReceipt {
        scope: AuthorizedOrganization::new(authorization, organization_id)?,
        operation_id,
    };
    service.execute_once(command, CommandContext::new()).await
}

pub(super) struct WorkConnectionHandler(pub Arc<dyn WorkConnectionUseCase>);

#[async_trait]
impl CommandHandler<DiscoverEntryConnections> for WorkConnectionHandler {
    async fn handle(
        &self,
        command: DiscoverEntryConnections,
    ) -> Result<Vec<VisibleWorkConnection>, CommandError> {
        self.0
            .discover_entry_connections(&command.entry)
            .await
            .map_err(command_error)
    }
}

#[async_trait]
impl CommandHandler<ManageEntryReference> for WorkConnectionHandler {
    async fn handle(
        &self,
        command: ManageEntryReference,
    ) -> Result<EntryReferenceResult, CommandError> {
        self.0
            .manage_entry_reference(
                command.scope.authorization(),
                command.reference,
                command.change,
            )
            .await
            .map_err(command_error)
    }
}

#[async_trait]
impl CommandHandler<ApplyWorkConnection> for WorkConnectionHandler {
    async fn handle(&self, command: ApplyWorkConnection) -> Result<Committed, CommandError> {
        self.0
            .apply(
                command.scope.authorization(),
                command.target,
                command.operation,
                command.change.mutation(),
            )
            .await
            .map_err(command_error)
    }
}

#[async_trait]
impl CommandHandler<ReadWorkConnectionReceipt> for WorkConnectionHandler {
    async fn handle(&self, command: ReadWorkConnectionReceipt) -> Result<Committed, CommandError> {
        self.0
            .receipt(command.scope.authorization(), command.operation_id)
            .await
            .map_err(command_error)
    }
}

pub(super) struct ListWorkConnections {
    scope: AuthorizedOrganization,
    id: Uuid,
}

impl ListWorkConnections {
    pub(super) const KEY: &str = "list_work_connections";
}

impl fmt::Debug for ListWorkConnections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListWorkConnections")
            .finish_non_exhaustive()
    }
}

impl Command for ListWorkConnections {
    type Result = WorkConnectionList;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.id
    }

    fn validate(&self) -> Result<(), CommandError> {
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ListWorkConnections> for WorkConnectionHandler {
    async fn handle(
        &self,
        command: ListWorkConnections,
    ) -> Result<WorkConnectionList, CommandError> {
        self.0
            .list(command.scope.authorization())
            .await
            .map_err(command_error)
    }
}

/// # Errors
/// Rejects missing or foreign administration and unavailable writer snapshots.
pub async fn list_work_connections(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    organization_id: Uuid,
) -> Result<WorkConnectionList, CommandError> {
    let command = ListWorkConnections {
        scope: AuthorizedOrganization::new(authorization, organization_id)?,
        id: Uuid::new_v4(),
    };
    service.execute_once(command, CommandContext::new()).await
}

pub(super) struct GetWorkConnection {
    scope: AuthorizedOrganization,
    id: Uuid,
    connection_id: Uuid,
}

impl GetWorkConnection {
    pub(super) const KEY: &str = "get_work_connection";
}

impl fmt::Debug for GetWorkConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GetWorkConnection").finish_non_exhaustive()
    }
}

impl Command for GetWorkConnection {
    type Result = ConnectionDetail;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.connection_id.is_nil() {
            return Err(invalid());
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<GetWorkConnection> for WorkConnectionHandler {
    async fn handle(&self, command: GetWorkConnection) -> Result<ConnectionDetail, CommandError> {
        self.0
            .get(command.scope.authorization(), command.connection_id)
            .await
            .map_err(command_error)
    }
}

/// # Errors
/// Rejects missing authority, invalid IDs and unregistered or absent connections.
pub async fn get_work_connection(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    organization_id: Uuid,
    connection_id: Uuid,
) -> Result<ConnectionDetail, CommandError> {
    let command = GetWorkConnection {
        scope: AuthorizedOrganization::new(authorization, organization_id)?,
        id: Uuid::new_v4(),
        connection_id,
    };
    service.execute_once(command, CommandContext::new()).await
}

pub(super) struct WorkConnectionErrorMapper;

impl CommandErrorMapper for WorkConnectionErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        command_error(
            error
                .downcast_ref()
                .copied()
                .unwrap_or(WriteError::Unavailable),
        )
    }
}

fn forbidden() -> CommandError {
    CommandError::authentication(
        "work_connection_forbidden",
        "Organization administration required",
    )
}

fn invalid() -> CommandError {
    CommandError::validation("work_connection_invalid", "Invalid connection request")
}

fn command_error(error: WriteError) -> CommandError {
    match error {
        WriteError::Unavailable | WriteError::Refused(Refusal::Exhausted) => {
            CommandError::infrastructure(
                "work_connection_unavailable",
                "Connection writer unavailable",
            )
        }
        WriteError::Refused(Refusal::Unauthorized) => forbidden(),
        WriteError::Refused(Refusal::InvalidConfiguration) => invalid(),
        WriteError::Refused(Refusal::WrongRegistration) => {
            CommandError::business("work_connection_not_found", "Connection not found")
        }
        WriteError::Refused(Refusal::EntryReferenceNotFound) => CommandError::business(
            "work_entry_reference_not_found",
            "Sign-in reference not found",
        ),
        WriteError::Refused(reason) => {
            CommandError::business("work_connection_conflict", reason.to_string())
        }
    }
}

#[cfg(test)]
mod tests;
