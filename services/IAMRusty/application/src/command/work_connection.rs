//! Private, one-shot administration commands.
//!
//! Only an authenticated Hive adapter may supply the fresh administration decision. Neither command
//! accepts a serialized principal, catalogue entry or provider outcome.

use std::{fmt, sync::Arc};

use async_trait::async_trait;
use iam_domain::{
    entity::work_connection::{Administration, Audit, Operation, Refusal},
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

use crate::usecase::work_connection::{WorkConnectionTarget, WorkConnectionUseCase};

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

struct AuthorizedTarget {
    principal: PrincipalRef,
    target: WorkConnectionTarget,
}

impl AuthorizedTarget {
    fn new(
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
    ) -> Result<Self, CommandError> {
        let Administration::Current {
            organization_id,
            principal,
        } = authorization
        else {
            return Err(forbidden());
        };
        if organization_id.is_nil()
            || organization_id != target.organization_id
            || principal.validate().is_err()
            || principal.subject.is_nil()
        {
            return Err(forbidden());
        }
        Ok(Self {
            principal: principal.clone(),
            target,
        })
    }

    const fn authorization(&self) -> Administration<'_> {
        Administration::Current {
            organization_id: self.target.organization_id,
            principal: &self.principal,
        }
    }

    fn validate(&self, operation_id: Uuid) -> Result<(), CommandError> {
        if self.target.registration_id.is_nil()
            || self.target.connection_id.is_nil()
            || operation_id.is_nil()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(super) struct ApplyWorkConnection {
    scope: AuthorizedTarget,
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
    type Result = Audit;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.operation.id
    }

    fn validate(&self) -> Result<(), CommandError> {
        if self.operation.correlation_id.is_nil() {
            return Err(invalid());
        }
        self.scope.validate(self.operation.id)
    }
}

pub(super) struct ReadWorkConnectionReceipt {
    scope: AuthorizedTarget,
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
    type Result = Option<Audit>;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn command_id(&self) -> Uuid {
        self.operation_id
    }

    fn validate(&self) -> Result<(), CommandError> {
        self.scope.validate(self.operation_id)
    }
}

/// # Errors
/// Returns validation, policy, dispatch or writer failures. Resolve an
/// uncertain commit with a fresh authorized receipt read, not a retry loop.
pub async fn apply_work_connection(
    service: &GenericCommandService,
    authorization: Administration<'_>,
    target: WorkConnectionTarget,
    operation: Operation,
    change: WorkConnectionChange,
) -> Result<Audit, CommandError> {
    let command = ApplyWorkConnection {
        scope: AuthorizedTarget::new(authorization, target)?,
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
    target: WorkConnectionTarget,
    operation_id: Uuid,
) -> Result<Option<Audit>, CommandError> {
    let command = ReadWorkConnectionReceipt {
        scope: AuthorizedTarget::new(authorization, target)?,
        operation_id,
    };
    service.execute_once(command, CommandContext::new()).await
}

pub(super) struct WorkConnectionHandler(pub Arc<dyn WorkConnectionUseCase>);

#[async_trait]
impl CommandHandler<ApplyWorkConnection> for WorkConnectionHandler {
    async fn handle(&self, command: ApplyWorkConnection) -> Result<Audit, CommandError> {
        self.0
            .apply(
                command.scope.authorization(),
                command.scope.target,
                command.operation,
                command.change.mutation(),
            )
            .await
            .map_err(command_error)
    }
}

#[async_trait]
impl CommandHandler<ReadWorkConnectionReceipt> for WorkConnectionHandler {
    async fn handle(
        &self,
        command: ReadWorkConnectionReceipt,
    ) -> Result<Option<Audit>, CommandError> {
        self.0
            .receipt(
                command.scope.authorization(),
                command.scope.target,
                command.operation_id,
            )
            .await
            .map_err(command_error)
    }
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
        WriteError::Refused(reason) => {
            CommandError::business("work_connection_conflict", reason.to_string())
        }
    }
}

#[cfg(test)]
mod tests;
