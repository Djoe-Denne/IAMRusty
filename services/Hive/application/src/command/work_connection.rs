use crate::organization_admission::{Operation, SharedBudget};
use async_trait::async_trait;
use hive_domain::port::{
    repository::WorkAdministrationRepository,
    work_connection::{IamWorkConnectionClient, WorkError, WorkReply, WorkRequest},
};
use rustycog::{
    command::{Command, CommandError, CommandErrorMapper, CommandHandler},
    permission::{
        Permission, PermissionChecker, PrincipalPolicy, PrincipalRef, ResourceRef, Subject,
    },
};
use std::{fmt, sync::Arc};
use uuid::Uuid;

pub struct AdministerWorkConnections {
    id: Uuid,
    organization: Uuid,
    actor: PrincipalRef,
    request: WorkRequest,
}

impl AdministerWorkConnections {
    pub(super) const KEY: &str = "administer_work_connections";

    #[must_use]
    pub fn new(organization: Uuid, actor: PrincipalRef, request: WorkRequest) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization,
            actor,
            request,
        }
    }
}

impl fmt::Debug for AdministerWorkConnections {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AdministerWorkConnections([redacted])")
    }
}

#[async_trait]
impl Command for AdministerWorkConnections {
    type Result = WorkReply;

    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization.is_nil()
            || self.actor.subject.is_nil()
            || self.actor.validate().is_err()
        {
            return Err(command_error(WorkError::Invalid));
        }
        Ok(())
    }
}

pub struct WorkAdministrationHandler {
    pub budget: SharedBudget,
    pub iam: Option<Arc<dyn IamWorkConnectionClient>>,
    pub writer: Arc<dyn WorkAdministrationRepository>,
    pub uncached: Arc<dyn PermissionChecker>,
    pub policy: Arc<PrincipalPolicy>,
}

#[async_trait]
impl CommandHandler<AdministerWorkConnections> for WorkAdministrationHandler {
    async fn handle(&self, command: AdministerWorkConnections) -> Result<WorkReply, CommandError> {
        let subject = Subject::from_principal(command.actor.clone(), &self.policy)
            .map_err(|_| command_error(WorkError::Forbidden))?;
        let resource = ResourceRef::new("organization", command.organization);
        if !self
            .uncached
            .check(subject, Permission::Admin, resource)
            .await
            .map_err(|_| unavailable())?
            || !self
                .writer
                .local_admin(command.organization, &command.actor)
                .await
                .map_err(|_| unavailable())?
        {
            return Err(command_error(WorkError::Forbidden));
        }
        let operation = match &command.request {
            WorkRequest::List | WorkRequest::Get { .. } | WorkRequest::Receipt { .. } => {
                Operation::Read
            }
            _ => Operation::Write,
        };
        self.budget.charge(command.organization, operation).await?;
        // No database transaction spans the private call. Each retry, receipt,
        // Finish and Enable must obtain a new decision.
        self.iam
            .as_ref()
            .ok_or_else(unavailable)?
            .dispatch(
                command.organization,
                &command.actor,
                command.id,
                &command.request,
            )
            .await
            .map_err(command_error)
    }
}

fn unavailable() -> CommandError {
    CommandError::infrastructure(
        "work_connection_unavailable",
        "Work administration unavailable",
    )
}

fn command_error(error: WorkError) -> CommandError {
    match error {
        WorkError::Invalid => {
            CommandError::validation("work_connection_invalid", "Invalid request")
        }
        WorkError::Forbidden => {
            CommandError::authentication("work_connection_forbidden", "Administration required")
        }
        WorkError::NotFound => {
            CommandError::business("work_connection_not_found", "Connection not found")
        }
        WorkError::Conflict => {
            CommandError::business("work_connection_conflict", "Connection conflict")
        }
        WorkError::Unavailable => unavailable(),
    }
}

pub(super) struct WorkAdministrationMapper;

impl CommandErrorMapper for WorkAdministrationMapper {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        unavailable()
    }
}
