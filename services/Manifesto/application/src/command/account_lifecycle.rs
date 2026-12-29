//! `RustyCog` commands for Manifesto project responsibilities, succession transfers, unarchival, and STORY-016 contributions (ADR 0425).

use crate::usecase::account_lifecycle::ProjectLifecycleUseCase;
use async_trait::async_trait;
use manifesto_domain::port::repository::account_lifecycle::{
    ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode, BulkUnarchiveOutcome,
    CreateContributionInput, CreateProjectSuccessionTransferInput, ProjectContributionView,
    ProjectLifecycleError, ProjectPendingTransfer, ProjectResponsibilityItem,
    UnarchiveProjectOutcome,
};
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::sync::Arc;
use uuid::Uuid;

fn map_err(err: ProjectLifecycleError) -> CommandError {
    match err {
        ProjectLifecycleError::NotFound => {
            CommandError::business("not_found", "Resource not found")
        }
        ProjectLifecycleError::PermissionDenied => {
            CommandError::authentication("permission_denied", "Permission denied")
        }
        ProjectLifecycleError::InvalidInput(msg) => CommandError::validation("invalid_input", msg),
        ProjectLifecycleError::ParentOrganizationArchived => CommandError::business(
            "conflict",
            "Parent organization is archived; unarchive the organization first",
        ),
        ProjectLifecycleError::PublicReopenRequiresStepUp => {
            CommandError::business("public_step_up_required", "Step-up required")
        }
        ProjectLifecycleError::TransferAlreadyEffective => CommandError::business(
            "conflict",
            "Transfer already effective and cannot be cancelled",
        ),
        ProjectLifecycleError::Conflict(msg) => CommandError::business("conflict", msg),
        ProjectLifecycleError::Unavailable => {
            CommandError::infrastructure("lifecycle_unavailable", "Lifecycle storage unavailable")
        }
    }
}

pub struct ProjectLifecycleErrorMapper;

impl CommandErrorMapper for ProjectLifecycleErrorMapper {
    fn map_error(&self, err: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        CommandError::infrastructure("lifecycle_unavailable", err.to_string())
    }
}

pub struct ProjectLifecycleCommandHandler {
    usecase: Arc<ProjectLifecycleUseCase>,
}

impl ProjectLifecycleCommandHandler {
    #[must_use]
    pub const fn new(usecase: Arc<ProjectLifecycleUseCase>) -> Self {
        Self { usecase }
    }
}

#[derive(Debug)]
pub struct AssessProjectResponsibilitiesCommand {
    id: Uuid,
    pub user_id: Uuid,
    pub issuer: String,
}

impl AssessProjectResponsibilitiesCommand {
    pub const KEY: &str = "assess_project_responsibilities";
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            user_id,
            issuer,
        }
    }
}

impl Command for AssessProjectResponsibilitiesCommand {
    type Result = Vec<ProjectResponsibilityItem>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.user_id.is_nil() || self.issuer.trim().is_empty() {
            return Err(CommandError::validation(
                "invalid_input",
                "Invalid principal",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<AssessProjectResponsibilitiesCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: AssessProjectResponsibilitiesCommand,
    ) -> Result<Vec<ProjectResponsibilityItem>, CommandError> {
        self.usecase
            .assess_responsibilities(cmd.user_id, &cmd.issuer)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct ListIncomingProjectTransfersCommand {
    id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl ListIncomingProjectTransfersCommand {
    pub const KEY: &str = "list_incoming_project_transfers";
    #[must_use]
    pub fn new(nominee_user_id: Uuid, nominee_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            nominee_user_id,
            nominee_issuer,
        }
    }
}

impl Command for ListIncomingProjectTransfersCommand {
    type Result = Vec<ProjectPendingTransfer>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.nominee_user_id.is_nil() || self.nominee_issuer.trim().is_empty() {
            return Err(CommandError::validation(
                "invalid_input",
                "Invalid principal",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ListIncomingProjectTransfersCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ListIncomingProjectTransfersCommand,
    ) -> Result<Vec<ProjectPendingTransfer>, CommandError> {
        self.usecase
            .list_incoming_transfers_for_nominee(cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct CreateProjectSuccessionTransferCommand {
    id: Uuid,
    pub input: CreateProjectSuccessionTransferInput,
}

impl CreateProjectSuccessionTransferCommand {
    pub const KEY: &str = "create_project_succession_transfer";
    #[must_use]
    pub fn new(input: CreateProjectSuccessionTransferInput) -> Self {
        Self {
            id: Uuid::new_v4(),
            input,
        }
    }
}

impl Command for CreateProjectSuccessionTransferCommand {
    type Result = ProjectPendingTransfer;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.input.project_id.is_nil() || self.input.nominee_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<CreateProjectSuccessionTransferCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: CreateProjectSuccessionTransferCommand,
    ) -> Result<ProjectPendingTransfer, CommandError> {
        self.usecase
            .create_succession_transfer(cmd.input)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct BulkProjectSuccessionTransferCommand {
    id: Uuid,
    pub project_ids: Vec<Uuid>,
    pub initiator_user_id: Uuid,
    pub initiator_issuer: String,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    pub nominee_email: Option<String>,
}

impl BulkProjectSuccessionTransferCommand {
    pub const KEY: &str = "bulk_project_succession_transfer";
    #[must_use]
    pub fn new(
        project_ids: Vec<Uuid>,
        initiator_user_id: Uuid,
        initiator_issuer: String,
        nominee_user_id: Uuid,
        nominee_issuer: String,
        nominee_email: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_ids,
            initiator_user_id,
            initiator_issuer,
            nominee_user_id,
            nominee_issuer,
            nominee_email,
        }
    }
}

impl Command for BulkProjectSuccessionTransferCommand {
    type Result = BulkProjectTransferOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project_ids.is_empty() || self.nominee_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid request"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<BulkProjectSuccessionTransferCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: BulkProjectSuccessionTransferCommand,
    ) -> Result<BulkProjectTransferOutcome, CommandError> {
        self.usecase
            .create_bulk_succession_transfers(
                &cmd.project_ids,
                cmd.initiator_user_id,
                &cmd.initiator_issuer,
                cmd.nominee_user_id,
                &cmd.nominee_issuer,
                cmd.nominee_email.as_deref(),
            )
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct CancelProjectSuccessionTransferCommand {
    id: Uuid,
    pub project_id: Uuid,
    pub transfer_id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
}

impl CancelProjectSuccessionTransferCommand {
    pub const KEY: &str = "cancel_project_succession_transfer";
    #[must_use]
    pub fn new(
        project_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_id,
            transfer_id,
            actor_user_id,
            actor_issuer,
        }
    }
}

impl Command for CancelProjectSuccessionTransferCommand {
    type Result = ();
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project_id.is_nil() || self.transfer_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<CancelProjectSuccessionTransferCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: CancelProjectSuccessionTransferCommand,
    ) -> Result<(), CommandError> {
        self.usecase
            .cancel_succession_transfer(
                cmd.project_id,
                cmd.transfer_id,
                cmd.actor_user_id,
                &cmd.actor_issuer,
                false,
            )
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct AcceptProjectSuccessionTransferCommand {
    id: Uuid,
    pub transfer_id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl AcceptProjectSuccessionTransferCommand {
    pub const KEY: &str = "accept_project_succession_transfer";
    #[must_use]
    pub fn new(transfer_id: Uuid, nominee_user_id: Uuid, nominee_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            transfer_id,
            nominee_user_id,
            nominee_issuer,
        }
    }
}

impl Command for AcceptProjectSuccessionTransferCommand {
    type Result = ProjectPendingTransfer;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.transfer_id.is_nil() || self.nominee_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<AcceptProjectSuccessionTransferCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: AcceptProjectSuccessionTransferCommand,
    ) -> Result<ProjectPendingTransfer, CommandError> {
        self.usecase
            .accept_succession_transfer(cmd.transfer_id, cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct DeclineProjectSuccessionTransferCommand {
    id: Uuid,
    pub transfer_id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl DeclineProjectSuccessionTransferCommand {
    pub const KEY: &str = "decline_project_succession_transfer";
    #[must_use]
    pub fn new(transfer_id: Uuid, nominee_user_id: Uuid, nominee_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            transfer_id,
            nominee_user_id,
            nominee_issuer,
        }
    }
}

impl Command for DeclineProjectSuccessionTransferCommand {
    type Result = ();
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.transfer_id.is_nil() || self.nominee_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<DeclineProjectSuccessionTransferCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: DeclineProjectSuccessionTransferCommand,
    ) -> Result<(), CommandError> {
        self.usecase
            .decline_succession_transfer(cmd.transfer_id, cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct ListArchivedOrgProjectsCommand {
    id: Uuid,
    pub organization_id: Uuid,
}

impl ListArchivedOrgProjectsCommand {
    pub const KEY: &str = "list_archived_org_projects";
    #[must_use]
    pub fn new(organization_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
        }
    }
}

impl Command for ListArchivedOrgProjectsCommand {
    type Result = Vec<ArchivedOrgProjectItem>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ListArchivedOrgProjectsCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ListArchivedOrgProjectsCommand,
    ) -> Result<Vec<ArchivedOrgProjectItem>, CommandError> {
        self.usecase
            .list_archived_org_projects(cmd.organization_id)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct UnarchiveProjectCommand {
    id: Uuid,
    pub project_id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
    pub has_public_step_up: bool,
}

impl UnarchiveProjectCommand {
    pub const KEY: &str = "unarchive_project";
    #[must_use]
    pub fn new(
        project_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: String,
        has_public_step_up: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_id,
            actor_user_id,
            actor_issuer,
            has_public_step_up,
        }
    }
}

impl Command for UnarchiveProjectCommand {
    type Result = UnarchiveProjectOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<UnarchiveProjectCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: UnarchiveProjectCommand,
    ) -> Result<UnarchiveProjectOutcome, CommandError> {
        self.usecase
            .unarchive_project(
                cmd.project_id,
                cmd.actor_user_id,
                &cmd.actor_issuer,
                cmd.has_public_step_up,
            )
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct BulkUnarchiveOrgProjectsCommand {
    id: Uuid,
    pub organization_id: Uuid,
    pub mode: BulkUnarchiveMode,
    pub selected_project_ids: Vec<Uuid>,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
    pub has_public_step_up: bool,
}

impl BulkUnarchiveOrgProjectsCommand {
    pub const KEY: &str = "bulk_unarchive_org_projects";
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        mode: BulkUnarchiveMode,
        selected_project_ids: Vec<Uuid>,
        actor_user_id: Uuid,
        actor_issuer: String,
        has_public_step_up: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
            mode,
            selected_project_ids,
            actor_user_id,
            actor_issuer,
            has_public_step_up,
        }
    }
}

impl Command for BulkUnarchiveOrgProjectsCommand {
    type Result = BulkUnarchiveOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<BulkUnarchiveOrgProjectsCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: BulkUnarchiveOrgProjectsCommand,
    ) -> Result<BulkUnarchiveOutcome, CommandError> {
        self.usecase
            .unarchive_organization_projects(
                cmd.organization_id,
                cmd.mode,
                &cmd.selected_project_ids,
                cmd.actor_user_id,
                &cmd.actor_issuer,
                cmd.has_public_step_up,
            )
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct ListProjectContributionsCommand {
    id: Uuid,
    pub project_id: Uuid,
}

impl ListProjectContributionsCommand {
    pub const KEY: &str = "list_project_contributions";
    #[must_use]
    pub fn new(project_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_id,
        }
    }
}

impl Command for ListProjectContributionsCommand {
    type Result = Vec<ProjectContributionView>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ListProjectContributionsCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ListProjectContributionsCommand,
    ) -> Result<Vec<ProjectContributionView>, CommandError> {
        self.usecase
            .list_contributions(cmd.project_id)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAttachmentPayload {
    pub file_name: String,
    pub content_type: String,
    pub content_base64: String,
}

const MAX_CONTRIBUTION_ATTACHMENTS: usize = 10;
const MAX_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;
const MAX_ATTACHMENT_BASE64_BYTES: usize = 7 * 1024 * 1024;
const MAX_CO_AUTHORS: usize = 50;
const MAX_TITLE_BYTES: usize = 256;

/// Decode base64 attachment payloads into domain attachment inputs.
///
/// # Errors
/// Returns an error if counts, names, types, or sizes violate bounds or base64 is invalid.
pub fn decode_attachment_payloads(
    items: Vec<CreateAttachmentPayload>,
) -> Result<
    Vec<manifesto_domain::port::repository::account_lifecycle::CreateContributionAttachmentInput>,
    &'static str,
> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    if items.len() > MAX_CONTRIBUTION_ATTACHMENTS {
        return Err("Too many attachments (maximum 10)");
    }
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    for item in items {
        let name = item.file_name.trim();
        let content_type = item.content_type.trim();
        if name.is_empty()
            || name.len() > 255
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
        {
            return Err("Invalid attachment file name");
        }
        if content_type.is_empty()
            || content_type.len() > 128
            || content_type.chars().any(char::is_control)
        {
            return Err("Invalid attachment content type");
        }
        if item.content_base64.len() > MAX_ATTACHMENT_BASE64_BYTES {
            return Err("Attachment exceeds 5 MiB limit");
        }
        let bytes = STANDARD
            .decode(item.content_base64.as_bytes())
            .map_err(|_| "Invalid base64 attachment payload")?;
        total_bytes = total_bytes.saturating_add(bytes.len());
        if bytes.len() > MAX_ATTACHMENT_BYTES || total_bytes > MAX_ATTACHMENT_BYTES {
            return Err("Attachment exceeds 5 MiB limit");
        }
        out.push(
            manifesto_domain::port::repository::account_lifecycle::CreateContributionAttachmentInput {
                file_name: name.to_owned(),
                content_type: content_type.to_owned(),
                content_bytes: bytes,
            },
        );
    }
    Ok(out)
}

#[derive(Debug)]
pub struct CreateProjectContributionCommand {
    id: Uuid,
    pub input: CreateContributionInput,
}

impl CreateProjectContributionCommand {
    pub const KEY: &str = "create_project_contribution";
    #[must_use]
    pub fn new(input: CreateContributionInput) -> Self {
        Self {
            id: Uuid::new_v4(),
            input,
        }
    }
}

impl Command for CreateProjectContributionCommand {
    type Result = ProjectContributionView;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.input.project_id.is_nil()
            || self.input.body.trim().is_empty()
            || self.input.co_author_user_ids.len() > MAX_CO_AUTHORS
            || self.input.attachments.len() > MAX_CONTRIBUTION_ATTACHMENTS
            || self
                .input
                .title
                .as_deref()
                .is_some_and(|t| t.len() > MAX_TITLE_BYTES)
        {
            return Err(CommandError::validation(
                "invalid_input",
                "Invalid contribution",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<CreateProjectContributionCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: CreateProjectContributionCommand,
    ) -> Result<ProjectContributionView, CommandError> {
        self.usecase
            .create_contribution(cmd.input)
            .await
            .map_err(map_err)
    }
}

#[derive(Debug)]
pub struct IncorporateProjectContributionCommand {
    id: Uuid,
    pub project_id: Uuid,
    pub contribution_id: Uuid,
}

impl IncorporateProjectContributionCommand {
    pub const KEY: &str = "incorporate_project_contribution";
    #[must_use]
    pub fn new(project_id: Uuid, contribution_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            project_id,
            contribution_id,
        }
    }
}

impl Command for IncorporateProjectContributionCommand {
    type Result = ProjectContributionView;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.project_id.is_nil() || self.contribution_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<IncorporateProjectContributionCommand> for ProjectLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: IncorporateProjectContributionCommand,
    ) -> Result<ProjectContributionView, CommandError> {
        self.usecase
            .incorporate_contribution(cmd.project_id, cmd.contribution_id)
            .await
            .map_err(map_err)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        decode_attachment_payloads, map_err, AcceptProjectSuccessionTransferCommand,
        AssessProjectResponsibilitiesCommand, BulkProjectSuccessionTransferCommand,
        BulkUnarchiveOrgProjectsCommand, CancelProjectSuccessionTransferCommand,
        CreateAttachmentPayload, CreateProjectContributionCommand,
        CreateProjectSuccessionTransferCommand, DeclineProjectSuccessionTransferCommand,
        IncorporateProjectContributionCommand, ListArchivedOrgProjectsCommand,
        ListIncomingProjectTransfersCommand, ListProjectContributionsCommand,
        ProjectLifecycleCommandHandler, ProjectLifecycleErrorMapper, UnarchiveProjectCommand,
    };
    use crate::usecase::account_lifecycle::ProjectLifecycleUseCase;
    use async_trait::async_trait;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use manifesto_domain::port::repository::account_lifecycle::{
        ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode,
        BulkUnarchiveOutcome, ContributionKind, CreateContributionInput,
        CreateProjectSuccessionTransferInput, CustodyPurgeBatch, PrivateMaterialAuthorEntry,
        ProjectContributionView, ProjectLifecycleError, ProjectLifecycleRepository,
        ProjectPendingTransfer, ProjectResponsibilityItem, ProjectSuccessionCandidate,
        UnarchiveProjectOutcome,
    };
    use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
    use rustycog::permission::PrincipalPolicy;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use uuid::Uuid;

    struct StubRepo;

    #[async_trait]
    impl ProjectLifecycleRepository for StubRepo {
        async fn list_user_organization_ids(
            &self,
            _: Uuid,
        ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            _: &str,
            _: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
        ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn list_pending_transfers_by_initiator(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn list_incoming_transfers_for_nominee(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn create_succession_transfer(
            &self,
            _: CreateProjectSuccessionTransferInput,
        ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
            Err(ProjectLifecycleError::NotFound)
        }
        async fn create_bulk_succession_transfers(
            &self,
            _: &[Uuid],
            _: Uuid,
            _: &str,
            _: Uuid,
            _: &str,
            _: Option<&str>,
        ) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError> {
            Ok(BulkProjectTransferOutcome {
                created_transfers: Vec::new(),
                skipped_already_pending_project_ids: Vec::new(),
            })
        }
        async fn cancel_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn accept_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
            Err(ProjectLifecycleError::NotFound)
        }
        async fn decline_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn archive_organization_projects(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn list_archived_org_projects(
            &self,
            _: Uuid,
        ) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn project_unarchive_meta(
            &self,
            _: Uuid,
        ) -> Result<Option<(String, Option<Uuid>, String)>, ProjectLifecycleError> {
            Ok(None)
        }
        async fn unarchive_project(
            &self,
            pid: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
            Ok(UnarchiveProjectOutcome {
                project_id: pid,
                status: "active".into(),
                visibility: "private".into(),
            })
        }
        async fn unarchive_organization_projects(
            &self,
            oid: Uuid,
            _: BulkUnarchiveMode,
            _: &[Uuid],
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
            Ok(BulkUnarchiveOutcome {
                organization_id: oid,
                unarchived_project_ids: Vec::new(),
                skipped_independent_project_ids: Vec::new(),
            })
        }
        async fn list_contributions(
            &self,
            _: Uuid,
        ) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn create_contribution(
            &self,
            _: CreateContributionInput,
        ) -> Result<ProjectContributionView, ProjectLifecycleError> {
            Err(ProjectLifecycleError::NotFound)
        }
        async fn incorporate_contribution(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<ProjectContributionView, ProjectLifecycleError> {
            Err(ProjectLifecycleError::NotFound)
        }
        async fn record_private_material_authors(
            &self,
            _: &[PrivateMaterialAuthorEntry],
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn is_private_material_erased(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<bool, ProjectLifecycleError> {
            Ok(false)
        }
        async fn list_unerased_private_materials(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<CustodyPurgeBatch>, ProjectLifecycleError> {
            Ok(Vec::new())
        }
        async fn mark_private_materials_erased(
            &self,
            _: Uuid,
            _: Uuid,
            _: &[Uuid],
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
        async fn apply_account_erasure(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<(), ProjectLifecycleError> {
            Ok(())
        }
    }

    #[test]
    fn maps_errors_and_validates_attachment_payloads() {
        for err in [
            ProjectLifecycleError::NotFound,
            ProjectLifecycleError::PermissionDenied,
            ProjectLifecycleError::InvalidInput("x".into()),
            ProjectLifecycleError::ParentOrganizationArchived,
            ProjectLifecycleError::PublicReopenRequiresStepUp,
            ProjectLifecycleError::TransferAlreadyEffective,
            ProjectLifecycleError::Conflict("x".into()),
            ProjectLifecycleError::Unavailable,
        ] {
            let _ = map_err(err);
        }
        assert!(matches!(
            ProjectLifecycleErrorMapper.map_error(Box::new(std::io::Error::other("io"))),
            CommandError::Infrastructure { .. }
        ));
        assert!(decode_attachment_payloads(vec![CreateAttachmentPayload {
            file_name: "../evil".into(),
            content_type: "text/plain".into(),
            content_base64: STANDARD.encode(b"a"),
        }])
        .is_err());
        assert!(decode_attachment_payloads(vec![CreateAttachmentPayload {
            file_name: "ok.txt".into(),
            content_type: String::new(),
            content_base64: STANDARD.encode(b"a"),
        }])
        .is_err());
        assert!(decode_attachment_payloads(vec![CreateAttachmentPayload {
            file_name: "ok.txt".into(),
            content_type: "text/plain".into(),
            content_base64: "%%%".into(),
        }])
        .is_err());
        assert!(decode_attachment_payloads(
            (0..11)
                .map(|_| CreateAttachmentPayload {
                    file_name: "a.txt".into(),
                    content_type: "text/plain".into(),
                    content_base64: STANDARD.encode(b"a"),
                })
                .collect()
        )
        .is_err());
    }

    #[test]
    fn rejects_invalid_manifesto_lifecycle_commands() {
        assert!(
            AssessProjectResponsibilitiesCommand::new(Uuid::nil(), "x".into())
                .validate()
                .is_err()
        );
        assert!(
            ListIncomingProjectTransfersCommand::new(Uuid::nil(), "x".into())
                .validate()
                .is_err()
        );
        assert!(DeclineProjectSuccessionTransferCommand::new(
            Uuid::nil(),
            Uuid::new_v4(),
            "x".into()
        )
        .validate()
        .is_err());
        assert!(ListArchivedOrgProjectsCommand::new(Uuid::nil())
            .validate()
            .is_err());
        assert!(
            UnarchiveProjectCommand::new(Uuid::nil(), Uuid::new_v4(), "x".into(), false)
                .validate()
                .is_err()
        );
        assert!(BulkUnarchiveOrgProjectsCommand::new(
            Uuid::nil(),
            BulkUnarchiveMode::AllEligible,
            vec![],
            Uuid::new_v4(),
            "x".into(),
            false
        )
        .validate()
        .is_err());
        assert!(ListProjectContributionsCommand::new(Uuid::nil())
            .validate()
            .is_err());
        assert!(
            IncorporateProjectContributionCommand::new(Uuid::nil(), Uuid::new_v4())
                .validate()
                .is_err()
        );
        assert!(
            CreateProjectContributionCommand::new(CreateContributionInput {
                project_id: Uuid::nil(),
                kind: ContributionKind::Message,
                parent_id: None,
                author_user_id: Uuid::new_v4(),
                author_issuer: "https://iam".into(),
                author_display_label: None,
                co_author_user_ids: Vec::new(),
                title: None,
                body: String::new(),
                attachments: Vec::new(),
            })
            .validate()
            .is_err()
        );
    }

    fn stub_handler() -> ProjectLifecycleCommandHandler {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let uc = Arc::new(ProjectLifecycleUseCase::new(
            Arc::new(StubRepo),
            policy,
            None,
            None,
        ));
        ProjectLifecycleCommandHandler::new(uc)
    }

    #[tokio::test]
    async fn executes_manifesto_transfer_command_handlers() {
        let handler = stub_handler();
        let (uid, tid, pid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let iss = "https://iam.test".to_owned();

        let inc = ListIncomingProjectTransfersCommand::new(uid, iss.clone());
        assert_eq!(inc.command_type(), ListIncomingProjectTransfersCommand::KEY);
        assert!(!inc.command_id().is_nil());
        inc.validate().expect("valid");
        assert!(matches!(
            handler.handle(inc).await.expect("incoming").as_slice(),
            []
        ));

        let dec = DeclineProjectSuccessionTransferCommand::new(tid, uid, iss.clone());
        assert_eq!(
            dec.command_type(),
            DeclineProjectSuccessionTransferCommand::KEY
        );
        assert!(!dec.command_id().is_nil());
        dec.validate().expect("valid");
        handler.handle(dec).await.expect("decline");

        let bulk = BulkProjectSuccessionTransferCommand::new(
            vec![pid],
            uid,
            iss.clone(),
            Uuid::new_v4(),
            iss.clone(),
            None,
        );
        assert!(!bulk.command_id().is_nil());
        assert_eq!(
            bulk.command_type(),
            BulkProjectSuccessionTransferCommand::KEY
        );
        bulk.validate().expect("valid");
        let _ = handler.handle(bulk).await.expect("bulk");

        let tr =
            CreateProjectSuccessionTransferCommand::new(CreateProjectSuccessionTransferInput {
                project_id: pid,
                initiator_user_id: uid,
                initiator_issuer: iss.clone(),
                nominee_user_id: Uuid::new_v4(),
                nominee_issuer: iss.clone(),
                nominee_email: None,
            });
        assert!(!tr.command_id().is_nil());
        assert_eq!(
            tr.command_type(),
            CreateProjectSuccessionTransferCommand::KEY
        );
        assert!(handler.handle(tr).await.is_err());

        let can = CancelProjectSuccessionTransferCommand::new(pid, tid, uid, iss.clone());
        assert!(!can.command_id().is_nil());
        assert_eq!(
            can.command_type(),
            CancelProjectSuccessionTransferCommand::KEY
        );
        handler.handle(can).await.expect("cancel");

        let acc = AcceptProjectSuccessionTransferCommand::new(tid, uid, iss);
        assert!(!acc.command_id().is_nil());
        assert_eq!(
            acc.command_type(),
            AcceptProjectSuccessionTransferCommand::KEY
        );
        assert!(handler.handle(acc).await.is_err());
    }

    #[tokio::test]
    async fn executes_manifesto_archive_and_contribution_command_handlers() {
        let handler = stub_handler();
        let (tid, pid, oid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());

        let arch = ListArchivedOrgProjectsCommand::new(oid);
        assert!(!arch.command_id().is_nil());
        assert_eq!(arch.command_type(), ListArchivedOrgProjectsCommand::KEY);
        assert!(matches!(
            handler.handle(arch).await.expect("arch").as_slice(),
            []
        ));

        let contribs = ListProjectContributionsCommand::new(pid);
        assert!(!contribs.command_id().is_nil());
        assert_eq!(
            contribs.command_type(),
            ListProjectContributionsCommand::KEY
        );
        assert!(matches!(
            handler.handle(contribs).await.expect("contribs").as_slice(),
            []
        ));

        let incorp = IncorporateProjectContributionCommand::new(pid, tid);
        assert!(!incorp.command_id().is_nil());
        assert_eq!(
            incorp.command_type(),
            IncorporateProjectContributionCommand::KEY
        );
        assert!(handler.handle(incorp).await.is_err());
    }
}
