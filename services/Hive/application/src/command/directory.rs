//! Directory administration through the same command registry as Hive resources.
use crate::organization_admission::Operation as BudgetOperation;
use crate::usecase::directory_policy::{AdministrationError, DirectoryPolicy, DirectoryStatus};
use async_trait::async_trait;
use hive_domain::port::{
    directory::{Group, Mapping, Preview, Report, Reservation, Rule, RuleChange, SourceKind},
    repository::directory_enrollment::{EnrollmentError, EnrollmentRequest},
};
use rustycog::{
    command::{
        Command, CommandContext, CommandError, CommandErrorMapper, CommandHandler,
        GenericCommandService,
    },
    permission::PrincipalRef,
};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc};
use uuid::Uuid;

/// References and requested intent only. Identity comes from gateway admission.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Enroll {
        enrollment_id: Uuid,
        profile_id: Uuid,
        binding_id: Uuid,
    },
    Report,
    Pull,
    Preview {
        mapping: Mapping,
    },
    Confirm {
        preview_id: Uuid,
    },
    Revoke {
        rule_id: Uuid,
    },
    CheckWithdrawal {
        issuer: String,
        subject: Uuid,
    },
    ReviewEmpty,
    ReviewRecovery {
        issuer: String,
        subject: Uuid,
    },
    Approve {
        review_id: Uuid,
    },
    Settle,
}

/// No credential, provider subject or raw directory record is exposed.
#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Enrollment {
        pending: Option<Reservation>,
    },
    Managed {
        enrollment_id: Uuid,
        profile_id: Uuid,
        binding_id: Uuid,
    },
    Status {
        kind: SourceKind,
        profile_id: Uuid,
        binding_id: Uuid,
        state: String,
        cursor: u64,
        revision: u64,
        report: Option<Report>,
        groups: Vec<Group>,
        rules: Vec<Rule>,
        pending_approval: bool,
    },
    Rule {
        rule: Rule,
    },
    Withdrawal {
        effective: bool,
        associated: bool,
        active: bool,
    },
    Review {
        preview: Preview,
    },
    Resolution {
        applied_revision: Option<u64>,
    },
}

pub struct DirectoryCommand {
    id: Uuid,
    org: Uuid,
    actor: PrincipalRef,
    operation: Operation,
    budget_operation: BudgetOperation,
}

impl DirectoryCommand {
    pub(super) const KEY: &str = "administer_directory";

    #[must_use]
    pub fn new(
        org: Uuid,
        actor: PrincipalRef,
        operation: Operation,
        budget_operation: BudgetOperation,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            org,
            actor,
            operation,
            budget_operation,
        }
    }
}

impl fmt::Debug for DirectoryCommand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("DirectoryCommand([redacted])")
    }
}

impl Command for DirectoryCommand {
    type Result = Outcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.org.is_nil() || self.actor.validate().is_err() || self.actor.subject.is_nil() {
            return Err(CommandError::validation(
                "directory_invalid",
                "Invalid directory request",
            ));
        }
        Ok(())
    }
}

pub(super) struct DirectoryHandler(pub(super) Arc<DirectoryPolicy>);

/// Private resource owner request with a verified principal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectDecision {
    pub organization: Uuid,
    pub actor: PrincipalRef,
    pub project: Option<Uuid>,
    pub action: rustycog::permission::Permission,
}

/// Maximum number of distinct organizations accepted in one batch read query.
pub const MAX_PROJECT_READ_BATCH: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectReadQuery {
    pub organization: Uuid,
    pub actor: PrincipalRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectReadBatchQuery {
    pub organizations: Vec<Uuid>,
    pub actor: PrincipalRef,
}

/// One private decision surface for the standalone listener and the monolith.
#[derive(Clone)]
pub struct ProjectAccess(Arc<GenericCommandService>);

impl ProjectAccess {
    #[must_use]
    pub const fn new(commands: Arc<GenericCommandService>) -> Self {
        Self(commands)
    }

    /// # Errors
    /// Invalid scopes and unavailable evidence cannot authorize a project.
    pub async fn resolve(
        &self,
        input: ProjectDecision,
    ) -> Result<hive_domain::port::directory::Verdict, CommandError> {
        self.0
            .execute_once(ResolveDirectoryAccess::new(input), CommandContext::new())
            .await
    }

    /// # Errors
    /// The caller must supply a complete principal and an authoritative owner.
    pub async fn reads(
        &self,
        input: ProjectReadQuery,
    ) -> Result<hive_domain::port::directory::ProjectReads, CommandError> {
        self.0
            .execute_once(
                ResolveProjectReads(Uuid::new_v4(), input),
                CommandContext::new(),
            )
            .await
    }

    /// # Errors
    /// The caller must supply a complete principal and a bounded batch of owners.
    pub async fn reads_batch(
        &self,
        input: ProjectReadBatchQuery,
    ) -> Result<std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>, CommandError>
    {
        self.0
            .execute_once(
                ResolveProjectReadsBatch(Uuid::new_v4(), input),
                CommandContext::new(),
            )
            .await
    }

    /// Return whether `organization_id` is currently archived (used by Manifesto unarchive checks).
    ///
    /// # Errors
    /// Fails if the organization is missing or Hive storage is unavailable.
    pub async fn is_organization_archived(
        &self,
        organization_id: Uuid,
    ) -> Result<bool, CommandError> {
        self.0
            .execute_once(
                crate::command::account_lifecycle::QueryOrgArchivedCommand::new(organization_id),
                CommandContext::new(),
            )
            .await
    }

    /// List active admins/owner of `organization_id` for Manifesto project succession planning.
    ///
    /// # Errors
    /// Fails if Hive storage is unavailable.
    pub async fn list_active_admins(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<hive_domain::port::account_lifecycle::OrgSuccessionCandidate>, CommandError>
    {
        self.0
            .execute_once(
                crate::command::account_lifecycle::ListOrgActiveAdminsCommand::new(organization_id),
                CommandContext::new(),
            )
            .await
    }
}

pub struct ResolveProjectReadsBatch(Uuid, ProjectReadBatchQuery);

impl ResolveProjectReadsBatch {
    pub(super) const KEY: &str = "resolve_directory_project_reads_batch";
}

impl fmt::Debug for ResolveProjectReadsBatch {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ResolveProjectReadsBatch([redacted])")
    }
}

impl Command for ResolveProjectReadsBatch {
    type Result = std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.1.organizations.is_empty()
            || self.1.organizations.len() > MAX_PROJECT_READ_BATCH
            || self.1.organizations.iter().any(Uuid::is_nil)
            || self.1.actor.subject.is_nil()
            || self.1.actor.validate().is_err()
        {
            return Err(CommandError::validation(
                "directory_invalid",
                "Invalid batch scope",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ResolveProjectReadsBatch> for DirectoryHandler {
    async fn handle(
        &self,
        command: ResolveProjectReadsBatch,
    ) -> Result<std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>, CommandError>
    {
        self.0
            .project_reads_batch(&command.1.organizations, &command.1.actor)
            .await
            .map_err(|_| unavailable())
    }
}

pub struct ResolveProjectReads(Uuid, ProjectReadQuery);

impl ResolveProjectReads {
    pub(super) const KEY: &str = "resolve_directory_project_reads";
}

impl fmt::Debug for ResolveProjectReads {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ResolveProjectReads([redacted])")
    }
}

fn validate_scope(org: Uuid, actor: &PrincipalRef) -> Result<(), CommandError> {
    if org.is_nil() || actor.subject.is_nil() || actor.validate().is_err() {
        return Err(CommandError::validation(
            "directory_invalid",
            "Invalid scope",
        ));
    }
    Ok(())
}

impl Command for ResolveProjectReads {
    type Result = hive_domain::port::directory::ProjectReads;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        validate_scope(self.1.organization, &self.1.actor)
    }
}

#[async_trait]
impl CommandHandler<ResolveProjectReads> for DirectoryHandler {
    async fn handle(
        &self,
        command: ResolveProjectReads,
    ) -> Result<hive_domain::port::directory::ProjectReads, CommandError> {
        self.0
            .project_reads(command.1.organization, &command.1.actor)
            .await
            .map_err(|_| unavailable())
    }
}

/// The request identity is allocated by Hive independently of the caller.
pub struct ResolveDirectoryAccess(Uuid, ProjectDecision);

impl ResolveDirectoryAccess {
    pub(super) const KEY: &str = "resolve_directory_access";

    #[must_use]
    pub fn new(input: ProjectDecision) -> Self {
        Self(Uuid::new_v4(), input)
    }
}

impl fmt::Debug for ResolveDirectoryAccess {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ResolveDirectoryAccess([redacted])")
    }
}

impl Command for ResolveDirectoryAccess {
    type Result = hive_domain::port::directory::Verdict;
    fn command_id(&self) -> Uuid {
        self.0
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.1.project.is_some_and(|id| id.is_nil()) {
            return Err(CommandError::validation(
                "directory_invalid",
                "Invalid scope",
            ));
        }
        validate_scope(self.1.organization, &self.1.actor)
    }
}

#[async_trait]
impl CommandHandler<ResolveDirectoryAccess> for DirectoryHandler {
    async fn handle(
        &self,
        command: ResolveDirectoryAccess,
    ) -> Result<hive_domain::port::directory::Verdict, CommandError> {
        let query = command.1;
        self.0
            .decision(
                query.organization,
                &query.actor,
                query.project,
                query.action,
            )
            .await
            .map_err(|_| unavailable())
    }
}

impl DirectoryHandler {
    async fn report(
        &self,
        actor: &PrincipalRef,
        org: Uuid,
        pull: bool,
        budget_operation: BudgetOperation,
    ) -> Result<Outcome, AdministrationError> {
        Ok(
            match self.0.report(actor, org, pull, budget_operation).await? {
                DirectoryStatus::Enrollment(pending) => Outcome::Enrollment { pending },
                DirectoryStatus::Published(reply, rules, pending_approval) => Outcome::Status {
                    kind: reply.binding.kind,
                    profile_id: reply.binding.scope.source,
                    binding_id: reply.binding.scope.population,
                    state: reply.state,
                    cursor: reply.cursor,
                    revision: reply.revision,
                    report: reply.report,
                    groups: reply.groups,
                    rules,
                    pending_approval,
                },
            },
        )
    }

    async fn dispatch(&self, request: DirectoryCommand) -> Result<Outcome, AdministrationError> {
        let org = request.org;
        let actor = &request.actor;
        let change = match request.operation {
            Operation::Enroll {
                enrollment_id,
                profile_id,
                binding_id,
            } => {
                let intent = EnrollmentRequest {
                    organization_id: org,
                    enrollment_id,
                    profile_id,
                    binding_id,
                    expected_revision: 0,
                };
                self.0.enroll(actor, intent).await?;
                return Ok(Outcome::Managed {
                    enrollment_id,
                    profile_id,
                    binding_id,
                });
            }
            Operation::Report | Operation::Pull => {
                return self
                    .report(
                        actor,
                        org,
                        matches!(request.operation, Operation::Pull),
                        request.budget_operation,
                    )
                    .await;
            }
            Operation::CheckWithdrawal { issuer, subject } => {
                let target =
                    PrincipalRef::new(issuer, subject).map_err(|_| EnrollmentError::Denied)?;
                let person = self.0.withdrawal(actor, org, &target).await?;
                return Ok(Outcome::Withdrawal {
                    effective: person.as_ref().is_some_and(|p| p.blocked),
                    associated: person.as_ref().is_some_and(|p| p.matched),
                    active: person.is_some_and(|p| p.active),
                });
            }
            Operation::ReviewEmpty => {
                return Ok(Outcome::Review {
                    preview: self.0.review(actor, org, None).await?,
                });
            }
            Operation::ReviewRecovery { issuer, subject } => {
                let target =
                    PrincipalRef::new(issuer, subject).map_err(|_| EnrollmentError::Denied)?;
                return Ok(Outcome::Review {
                    preview: self.0.review(actor, org, Some(&target)).await?,
                });
            }
            Operation::Approve { review_id } => {
                return Ok(Outcome::Resolution {
                    applied_revision: Some(self.0.approve(actor, org, review_id).await?),
                });
            }
            Operation::Settle => {
                return Ok(Outcome::Resolution {
                    applied_revision: self.0.settle(actor, org).await?,
                });
            }
            Operation::Preview { mapping } => RuleChange::Preview(mapping),
            Operation::Confirm { preview_id } => RuleChange::Confirm(preview_id),
            Operation::Revoke { rule_id } => RuleChange::Revoke(rule_id),
        };
        Ok(Outcome::Rule {
            rule: self.0.change(actor, org, change).await?,
        })
    }
}

fn unavailable() -> CommandError {
    CommandError::infrastructure("directory_unavailable", "Directory temporarily unavailable")
}

#[async_trait]
impl CommandHandler<DirectoryCommand> for DirectoryHandler {
    async fn handle(&self, request: DirectoryCommand) -> Result<Outcome, CommandError> {
        self.dispatch(request).await.map_err(|error| match error {
            AdministrationError::Admission(refusal) => refusal.into(),
            AdministrationError::Enrollment(EnrollmentError::Denied) => {
                CommandError::authentication("directory_denied", "Administration required")
            }
            AdministrationError::Enrollment(EnrollmentError::Conflict) => {
                CommandError::business("directory_conflict", "Directory state changed")
            }
            AdministrationError::Enrollment(EnrollmentError::Unavailable) => unavailable(),
        })
    }
}

pub(super) struct DirectoryMapper;

impl CommandErrorMapper for DirectoryMapper {
    fn map_error(&self, _: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        unavailable()
    }
}

#[cfg(test)]
mod batch_command_tests {
    use super::{
        DirectoryMapper, ProjectAccess, ProjectReadBatchQuery, ResolveProjectReadsBatch,
        MAX_PROJECT_READ_BATCH,
    };
    use async_trait::async_trait;
    use rustycog::command::{
        Command, CommandError, CommandHandler, CommandRegistryBuilder, GenericCommandService,
    };
    use rustycog::permission::PrincipalRef;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;
    use uuid::Uuid;

    struct StubBatchHandler(Uuid);
    #[async_trait]
    impl CommandHandler<ResolveProjectReadsBatch> for StubBatchHandler {
        async fn handle(
            &self,
            command: ResolveProjectReadsBatch,
        ) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, CommandError> {
            Ok(command
                .1
                .organizations
                .into_iter()
                .filter(|org| *org == self.0)
                .map(|org| (org, BTreeSet::new()))
                .collect())
        }
    }

    #[test]
    fn batch_query_validates_bounds_and_redacts_debug() {
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let empty = ResolveProjectReadsBatch(
            Uuid::new_v4(),
            ProjectReadBatchQuery {
                organizations: Vec::new(),
                actor: actor.clone(),
            },
        );
        assert!(empty.validate().is_err());

        let too_many = ResolveProjectReadsBatch(
            Uuid::new_v4(),
            ProjectReadBatchQuery {
                organizations: (0..=MAX_PROJECT_READ_BATCH)
                    .map(|_| Uuid::new_v4())
                    .collect(),
                actor: actor.clone(),
            },
        );
        assert!(too_many.validate().is_err());

        let nil_org = ResolveProjectReadsBatch(
            Uuid::new_v4(),
            ProjectReadBatchQuery {
                organizations: vec![Uuid::nil()],
                actor: actor.clone(),
            },
        );
        assert!(nil_org.validate().is_err());

        let id = Uuid::new_v4();
        let valid = ResolveProjectReadsBatch(
            id,
            ProjectReadBatchQuery {
                organizations: vec![Uuid::new_v4(), Uuid::new_v4()],
                actor,
            },
        );
        assert_eq!(valid.command_id(), id);
        assert_eq!(valid.command_type(), ResolveProjectReadsBatch::KEY);
        assert!(valid.validate().is_ok());
        assert_eq!(format!("{valid:?}"), "ResolveProjectReadsBatch([redacted])");
    }

    #[tokio::test]
    async fn project_access_reads_batch_executes_registered_command() {
        let local_org = Uuid::new_v4();
        let skipped_org = Uuid::new_v4();
        let registry = CommandRegistryBuilder::new()
            .register::<ResolveProjectReadsBatch, _>(
                ResolveProjectReadsBatch::KEY.to_owned(),
                Arc::new(StubBatchHandler(local_org)),
                Arc::new(DirectoryMapper),
            )
            .build();
        let access = ProjectAccess::new(Arc::new(GenericCommandService::new(Arc::new(registry))));
        let actor = PrincipalRef::new("https://iam.test", Uuid::new_v4()).expect("actor");
        let scope = access
            .reads_batch(ProjectReadBatchQuery {
                organizations: vec![local_org, skipped_org],
                actor,
            })
            .await
            .expect("batch");
        assert!(scope.contains_key(&local_org));
        assert!(!scope.contains_key(&skipped_org));
    }
}
