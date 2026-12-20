//! One-shot provisioning commands. The authenticated context is independent of
//! the submitted facts; the repository rechecks current authority under its lock.

use std::{fmt, sync::Arc};

use async_trait::async_trait;
use rustycog::command::{Command, CommandError, CommandHandler};
use uuid::Uuid;
use work_connect_domain::{
    port::repository::{Committed, ProvisioningRepository},
    provisioning::{
        Admin, Authority, Binding, Claim, Coverage, Cut, Edge, Head, Input, Issue, Mutation,
        Reason, Receipt, Scope, MAX_CHANGES, MAX_RECORDS,
    },
    Failure,
};

use super::map_failure;
use work_connect_domain::provisioning::scim;

// No Clone: GenericCommandService::execute_once is the only execution path.
struct Scoped<T> {
    id: Uuid,
    authority: Authority,
    request: T,
}

impl<T> Scoped<T> {
    fn new(authority: Authority, request: T) -> Self {
        Self {
            id: Uuid::new_v4(),
            authority,
            request,
        }
    }
}

impl<T> fmt::Debug for Scoped<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scoped")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

const fn issue_code(issue: Issue) -> &'static str {
    match issue {
        Issue::Interrupted => "interrupted",
        Issue::Visibility => "visibility",
        Issue::Pages => "pages",
        Issue::Proof => "proof",
        Issue::Missing => "missing",
        Issue::Ambiguous => "ambiguous",
        Issue::Nested => "nested",
    }
}

fn failure(reason: Reason) -> CommandError {
    match reason {
        Reason::Denied => {
            CommandError::authentication("provisioning_denied", "Provisioning denied")
        }
        Reason::Invalid(issue) => CommandError::validation(
            format!("provisioning_invalid_{}", issue_code(issue)),
            "Invalid directory change",
        ),
        Reason::Conflict => {
            CommandError::business("provisioning_conflict", "Conflicting directory change")
        }
        Reason::Stale => {
            CommandError::business("provisioning_stale", "Superseded directory change")
        }
        Reason::Incomplete(issue) => CommandError::business(
            format!("provisioning_incomplete_{}", issue_code(issue)),
            "Incomplete directory snapshot",
        ),
        Reason::Unavailable => map_failure(Failure::Unavailable),
    }
}

fn require(allowed: bool) -> Result<(), CommandError> {
    allowed.then_some(()).ok_or_else(|| failure(Reason::Denied))
}

fn administrator(authority: Authority, actor: Admin, scope: Scope) -> Result<(), CommandError> {
    require(
        authority == Authority::Administrator(actor) && actor.organization == scope.organization,
    )
}

fn workload(authority: Authority, binding: Binding) -> Result<(), CommandError> {
    require(binding.enabled && authority == Authority::Workload(binding))
}

fn edge_in_scope(Edge(group, person): &Edge, scope: Scope) -> bool {
    group.0 == scope && person.0 == scope
}

fn snapshot(cut: &Cut) -> Result<(), CommandError> {
    let data = &cut.snapshot;
    let scope = cut.envelope.binding.scope;
    if data.people.len() + data.groups.len() + data.edges.len() > MAX_RECORDS {
        return Err(failure(Reason::Unavailable));
    }
    require(
        data.people.keys().all(|key| key.0 == scope)
            && data.groups.keys().all(|key| key.0 == scope)
            && data.edges.iter().all(|edge| edge_in_scope(edge, scope)),
    )
}

fn in_scope(change: &Mutation, scope: Scope) -> bool {
    match change {
        Mutation::Person(key, _) | Mutation::Status(key, _) | Mutation::DeletePerson(key) => {
            key.0 == scope
        }
        Mutation::Group(key, _) | Mutation::DeleteGroup(key) => key.0 == scope,
        Mutation::Add(edge) | Mutation::Remove(edge) => edge_in_scope(edge, scope),
        Mutation::Unresolved(_) => true,
    }
}

/// Select or explicitly replace a population's source.
#[derive(Debug)]
pub struct ClaimSourceCommand(Scoped<Claim>);

impl ClaimSourceCommand {
    pub(super) const KEY: &str = "provisioning_claim";

    /// Supply the authenticated administrator separately from the reviewed claim.
    #[must_use]
    pub fn new(authority: Authority, claim: Claim) -> Self {
        Self(Scoped::new(authority, claim))
    }
}

impl Command for ClaimSourceCommand {
    type Result = Head;

    fn command_id(&self) -> Uuid {
        self.0.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn validate(&self) -> Result<(), CommandError> {
        let claim = &self.0.request;
        administrator(self.0.authority, claim.admin, claim.scope)?;
        require(claim.reviewed.is_none_or(|previous| {
            previous.scope.organization == claim.scope.organization
                && previous.scope.population == claim.scope.population
        }))
    }
}

/// Retain immutable snapshot evidence without publication.
#[derive(Debug)]
pub struct StageSnapshotCommand(Scoped<(Cut, Coverage)>);

impl StageSnapshotCommand {
    pub(super) const KEY: &str = "provisioning_stage";

    /// The workload binding is resolved before processing the staged data.
    #[must_use]
    pub fn new(authority: Authority, cut: Cut, coverage: Coverage) -> Self {
        Self(Scoped::new(authority, (cut, coverage)))
    }
}

impl Command for StageSnapshotCommand {
    type Result = ();

    fn command_id(&self) -> Uuid {
        self.0.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn validate(&self) -> Result<(), CommandError> {
        let (cut, _) = &self.0.request;
        workload(self.0.authority, cut.envelope.binding)?;
        snapshot(cut)
    }
}

/// Submit a source change or an explicitly authorized administrator decision.
#[derive(Debug)]
pub struct ApplyProvisioningCommand(Scoped<Input>);

impl ApplyProvisioningCommand {
    pub(super) const KEY: &str = "provisioning_apply";

    /// Keep the original operation and control identities for durable replay.
    #[must_use]
    pub fn new(authority: Authority, input: Input) -> Self {
        Self(Scoped::new(authority, input))
    }
}

impl Command for ApplyProvisioningCommand {
    type Result = Committed;

    fn command_id(&self) -> Uuid {
        self.0.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn validate(&self) -> Result<(), CommandError> {
        let authority = self.0.authority;
        match &self.0.request {
            Input::Delta(delta) => {
                let binding = delta.envelope.binding;
                workload(authority, binding)?;
                if delta.changes.len() > MAX_CHANGES {
                    return Err(failure(Reason::Unavailable));
                }
                require(
                    delta
                        .changes
                        .iter()
                        .all(|change| in_scope(change, binding.scope)),
                )
            }
            Input::FinishCut(cut) => {
                workload(authority, cut.envelope.binding)?;
                snapshot(cut)
            }
            Input::ConfirmCut(control, _, cut) => {
                let binding = cut.envelope.binding;
                administrator(authority, control.admin, binding.scope)?;
                require(binding.enabled)?;
                snapshot(cut)
            }
            Input::ApproveRecovery(control, proof) => {
                let binding = proof.active.binding;
                administrator(authority, control.admin, binding.scope)?;
                require(binding.enabled && proof.person.0 == binding.scope)
            }
            // Only drain_next may select a successor from durable storage.
            Input::Drain(_) => Err(failure(Reason::Denied)),
        }
    }
}

/// Ask the writer to process at most one eligible, persisted successor.
#[derive(Debug)]
pub struct DrainNextCommand(Scoped<()>);

impl DrainNextCommand {
    pub(super) const KEY: &str = "provisioning_drain_next";

    /// No caller-supplied delta can be injected into a drain.
    #[must_use]
    pub fn new(authority: Authority) -> Self {
        Self(Scoped::new(authority, ()))
    }
}

impl Command for DrainNextCommand {
    type Result = Option<Receipt>;

    fn command_id(&self) -> Uuid {
        self.0.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn validate(&self) -> Result<(), CommandError> {
        require(matches!(self.0.authority, Authority::Workload(binding) if binding.enabled))
    }
}

pub(super) struct ProvisioningHandler(pub(super) Arc<dyn ProvisioningRepository>);

/// One private workload request. Debug output only contains the command ID.
#[derive(Debug)]
pub struct ScimCommand(Scoped<scim::Request>);

impl ScimCommand {
    pub(super) const KEY: &str = "provisioning_scim";

    /// Bind parsed input to the independently authenticated workload.
    #[must_use]
    pub fn new(binding: Binding, request: scim::Request) -> Self {
        Self(Scoped::new(Authority::Workload(binding), request))
    }
}

impl Command for ScimCommand {
    type Result = Result<scim::Reply, scim::Problem>;

    fn command_id(&self) -> Uuid {
        self.0.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }

    fn validate(&self) -> Result<(), CommandError> {
        require(matches!(self.0.authority, Authority::Workload(b)
            if b.enabled && b.kind == work_connect_domain::provisioning::SourceKind::Scim))
    }
}

#[async_trait]
impl CommandHandler<ScimCommand> for ProvisioningHandler {
    async fn handle(
        &self,
        command: ScimCommand,
    ) -> Result<Result<scim::Reply, scim::Problem>, CommandError> {
        let response = self.0.scim(command.0.authority, &command.0.request).await;
        if matches!(response, Err(scim::Problem::Unavailable)) {
            return Err(failure(Reason::Unavailable));
        }
        Ok(response)
    }
}

#[async_trait]
impl CommandHandler<ClaimSourceCommand> for ProvisioningHandler {
    async fn handle(&self, command: ClaimSourceCommand) -> Result<Head, CommandError> {
        self.0
            .claim(command.0.authority, &command.0.request)
            .await
            .map_err(failure)
    }
}

#[async_trait]
impl CommandHandler<StageSnapshotCommand> for ProvisioningHandler {
    async fn handle(&self, command: StageSnapshotCommand) -> Result<(), CommandError> {
        let (cut, coverage) = &command.0.request;
        self.0
            .stage(command.0.authority, cut, *coverage)
            .await
            .map_err(failure)
    }
}

#[async_trait]
impl CommandHandler<ApplyProvisioningCommand> for ProvisioningHandler {
    async fn handle(&self, command: ApplyProvisioningCommand) -> Result<Committed, CommandError> {
        self.0
            .apply(command.0.authority, &command.0.request)
            .await
            .map_err(failure)
    }
}

#[async_trait]
impl CommandHandler<DrainNextCommand> for ProvisioningHandler {
    async fn handle(&self, command: DrainNextCommand) -> Result<Option<Receipt>, CommandError> {
        self.0
            .drain_next(command.0.authority)
            .await
            .map_err(failure)
    }
}
