//! Separate administrative and Manifesto capabilities. Browser commands can
//! never read or write private records through the recovery surface.
use crate::usecase::directory_policy::DirectoryPolicy;
use async_trait::async_trait;
use hive_domain::port::{
    custody::{Action, Custody, Fault, MaterialPart, Purpose, Report, Scope},
    directory::Verdict,
    repository::directory_enrollment::EnrollmentError,
};
use rustycog::{
    command::{Command, CommandError, CommandErrorMapper, CommandHandler},
    permission::{Permission, PrincipalRef},
};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc};
use uuid::Uuid;
use zeroize::Zeroizing;

pub struct Administration {
    id: Uuid,
    organization: Uuid,
    actor: PrincipalRef,
    action: Action,
}

impl Administration {
    pub(super) const KEY: &str = "administer_organization_custody";

    #[must_use]
    pub fn new(organization: Uuid, actor: PrincipalRef, action: Action) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization,
            actor,
            action,
        }
    }
}

impl fmt::Debug for Administration {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Administration([redacted])")
    }
}

fn validate(actor: &PrincipalRef, org: Uuid) -> Result<(), CommandError> {
    if org.is_nil() || actor.subject.is_nil() || actor.validate().is_err() {
        return Err(CommandError::validation(
            "invalid_scope",
            "Invalid protection scope",
        ));
    }
    Ok(())
}

impl Command for Administration {
    type Result = Report;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        validate(&self.actor, self.organization)
    }
}

/// Private service request. Manifesto resolves owner, reader and project
/// permissions before this second check of the current organization policy.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRequest {
    pub organization: Uuid,
    pub actor: PrincipalRef,
    pub project: Uuid,
    pub revision: i64,
    pub operation: ProjectOperation,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProjectOperation {
    Prepare { record: Uuid, payload: String },
    Settle { record: Uuid, committed: bool },
    Recover { record: Uuid },
    Append { parts: Vec<MaterialPart> },
    ReadPart { record: Uuid, purpose: Purpose },
    EraseRecords { records: Vec<Uuid> },
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ProjectResult {
    Prepared {
        record: Uuid,
    },
    Settled {
        record: Uuid,
        committed: bool,
    },
    Recovered {
        payload: String,
    },
    Appended {
        records: Vec<Uuid>,
    },
    Part {
        record: Uuid,
        purpose: Purpose,
        payload: String,
    },
    Erased {
        count: usize,
    },
}

pub struct ProjectCommand(Uuid, ProjectRequest);

impl ProjectCommand {
    pub(super) const KEY: &str = "protect_project";

    #[must_use]
    pub fn new(request: ProjectRequest) -> Self {
        Self(Uuid::new_v4(), request)
    }
}

impl fmt::Debug for ProjectCommand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ProjectCommand([redacted])")
    }
}

impl Command for ProjectCommand {
    type Result = ProjectResult;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        validate(&self.1.actor, self.1.organization)?;
        let valid = match &self.1.operation {
            ProjectOperation::Prepare { record, .. }
            | ProjectOperation::Settle { record, .. }
            | ProjectOperation::Recover { record } => !record.is_nil(),
            ProjectOperation::Append { parts } => MaterialPart::valid_batch(parts),
            ProjectOperation::ReadPart { record, purpose } => {
                !record.is_nil() && purpose.project_material()
            }
            ProjectOperation::EraseRecords { records } => {
                (1..=64).contains(&records.len()) && records.iter().all(|id| !id.is_nil())
            }
        };
        if self.1.project.is_nil() || self.1.revision < 0 || !valid {
            return Err(CommandError::validation(
                "invalid_project",
                "Invalid project",
            ));
        }
        Ok(())
    }
}

pub struct CustodyHandler {
    pub directory: Arc<DirectoryPolicy>,
    pub store: Arc<dyn Custody>,
}

fn failure(error: Fault) -> CommandError {
    match error {
        Fault::Denied => CommandError::authentication("custody_denied", "Current access required"),
        Fault::Conflict => {
            CommandError::business("custody_conflict", "Review the current protection state")
        }
        _ => CommandError::infrastructure("custody_unavailable", "Protection unavailable"),
    }
}

fn directory_error(error: EnrollmentError) -> CommandError {
    match error {
        EnrollmentError::Denied => failure(Fault::Denied),
        EnrollmentError::Conflict | EnrollmentError::Unavailable => failure(Fault::Unavailable),
    }
}

impl CustodyHandler {
    async fn check(
        &self,
        organization: Uuid,
        actor: &PrincipalRef,
        project: Option<Uuid>,
        permission: Permission,
    ) -> Result<(), CommandError> {
        let verdict = self
            .directory
            .decision(organization, actor, project, permission)
            .await
            .map_err(directory_error)?;
        if verdict == Verdict::Denied {
            return Err(failure(Fault::Denied));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<Administration> for CustodyHandler {
    async fn handle(&self, command: Administration) -> Result<Report, CommandError> {
        let Administration {
            organization,
            actor,
            action,
            ..
        } = command;
        self.directory
            .administrator(&actor, organization)
            .await
            .map_err(directory_error)?;
        self.check(organization, &actor, None, Permission::Admin)
            .await?;
        let operation = if action == Action::Report {
            crate::organization_admission::Operation::Read
        } else {
            crate::organization_admission::Operation::Write
        };
        self.directory
            .budget
            .charge(organization, operation)
            .await?;
        self.store
            .administer(organization, &actor, action)
            .await
            .map_err(failure)
    }
}

#[async_trait]
impl CommandHandler<ProjectCommand> for CustodyHandler {
    async fn handle(&self, command: ProjectCommand) -> Result<ProjectResult, CommandError> {
        let ProjectRequest {
            organization,
            actor,
            project,
            revision,
            operation,
        } = command.1;
        let scope = Scope {
            organization,
            object: project,
            purpose: Purpose::Project,
            revision,
        };
        match operation {
            ProjectOperation::Prepare { record, payload } => {
                let clear = Zeroizing::new(payload);
                self.check(organization, &actor, Some(project), Permission::Write)
                    .await?;
                self.store
                    .prepare_project(scope, &actor, record, clear.as_bytes())
                    .await
                    .map_err(failure)?;
                Ok(ProjectResult::Prepared { record })
            }
            ProjectOperation::Settle { record, committed } => {
                // This is the writer's durable transaction receipt. It cannot
                // grant access or use a key, even following a withdrawal.
                self.store
                    .settle_project(scope, &actor, record, committed)
                    .await
                    .map_err(failure)?;
                Ok(ProjectResult::Settled { record, committed })
            }
            ProjectOperation::Recover { record } => {
                self.check(organization, &actor, Some(project), Permission::Read)
                    .await?;
                let clear = self.store.recover(scope, record).await.map_err(failure)?;
                let payload = std::str::from_utf8(&clear)
                    .map_err(|_| failure(Fault::Integrity))?
                    .to_owned();
                Ok(ProjectResult::Recovered { payload })
            }
            ProjectOperation::Append { parts } => {
                self.check(organization, &actor, Some(project), Permission::Write)
                    .await?;
                self.store
                    .append_materials(scope, &parts)
                    .await
                    .map_err(failure)?;
                Ok(ProjectResult::Appended {
                    records: parts.iter().map(|part| part.record).collect(),
                })
            }
            ProjectOperation::ReadPart { record, purpose } => {
                if !purpose.project_material() {
                    return Err(failure(Fault::Denied));
                }
                self.check(organization, &actor, Some(project), Permission::Read)
                    .await?;
                let clear = self
                    .store
                    .recover(Scope { purpose, ..scope }, record)
                    .await
                    .map_err(failure)?;
                let payload = std::str::from_utf8(&clear)
                    .map_err(|_| failure(Fault::Integrity))?
                    .to_owned();
                Ok(ProjectResult::Part {
                    record,
                    purpose,
                    payload,
                })
            }
            ProjectOperation::EraseRecords { records } => {
                // Triggered by Manifesto's authoritative account-erasure hook over
                // the private mTLS custody surface; never releases plaintext or uses
                // any wrapping key, even after the user's membership is removed.
                let count = self
                    .store
                    .erase_records(organization, project, &records)
                    .await
                    .map_err(failure)?;
                Ok(ProjectResult::Erased { count })
            }
        }
    }
}

pub(super) struct CustodyMapper;

impl CommandErrorMapper for CustodyMapper {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        failure(Fault::Unavailable)
    }
}
