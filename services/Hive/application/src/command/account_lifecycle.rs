//! `RustyCog` commands for Hive organization lifecycle, archival, and succession transfers (ADR 0425).

use crate::usecase::account_lifecycle::OrganizationLifecycleUseCase;
use async_trait::async_trait;
use hive_domain::port::account_lifecycle::{
    CreateOrgSuccessionTransferInput, OrgArchiveOutcome, OrgLifecycleError, OrgPendingTransfer,
    OrgResponsibilityItem, OrgSuccessionCandidate, OrgTransferRole, OrgUnarchiveOutcome,
};
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
use std::sync::Arc;
use uuid::Uuid;

fn map_lifecycle_error(err: OrgLifecycleError) -> CommandError {
    match err {
        OrgLifecycleError::NotFound => CommandError::business("not_found", "Resource not found"),
        OrgLifecycleError::PermissionDenied => {
            CommandError::authentication("permission_denied", "Permission denied")
        }
        OrgLifecycleError::InvalidInput(msg) => CommandError::validation("invalid_input", msg),
        OrgLifecycleError::TransferAlreadyEffective => CommandError::business(
            "transfer_already_effective",
            "Transfer already effective and cannot be cancelled",
        ),
        OrgLifecycleError::Conflict(msg) => CommandError::business("lifecycle_conflict", msg),
        OrgLifecycleError::CascadeUnavailable => CommandError::infrastructure(
            "cascade_unavailable",
            "Project archive cascade unavailable",
        ),
        OrgLifecycleError::Unavailable => {
            CommandError::infrastructure("lifecycle_unavailable", "Lifecycle storage unavailable")
        }
    }
}

pub struct OrgLifecycleErrorMapper;

impl CommandErrorMapper for OrgLifecycleErrorMapper {
    fn map_error(&self, err: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        CommandError::infrastructure("lifecycle_unavailable", err.to_string())
    }
}

/// Shared handler executing all Hive organization lifecycle commands via [`OrganizationLifecycleUseCase`].
pub struct OrgLifecycleCommandHandler {
    usecase: Arc<OrganizationLifecycleUseCase>,
}

impl OrgLifecycleCommandHandler {
    #[must_use]
    pub const fn new(usecase: Arc<OrganizationLifecycleUseCase>) -> Self {
        Self { usecase }
    }
}

#[derive(Debug)]
pub struct AssessOrgResponsibilitiesCommand {
    id: Uuid,
    pub user_id: Uuid,
    pub issuer: String,
}

impl AssessOrgResponsibilitiesCommand {
    pub const KEY: &str = "assess_org_responsibilities";
    #[must_use]
    pub fn new(user_id: Uuid, issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            user_id,
            issuer,
        }
    }
}

impl Command for AssessOrgResponsibilitiesCommand {
    type Result = Vec<OrgResponsibilityItem>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.user_id.is_nil() || self.issuer.trim().is_empty() {
            return Err(CommandError::validation(
                "invalid_principal",
                "Invalid principal",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<AssessOrgResponsibilitiesCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: AssessOrgResponsibilitiesCommand,
    ) -> Result<Vec<OrgResponsibilityItem>, CommandError> {
        self.usecase
            .assess_responsibilities(cmd.user_id, &cmd.issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct ListIncomingOrgTransfersCommand {
    id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl ListIncomingOrgTransfersCommand {
    pub const KEY: &str = "list_incoming_org_transfers";
    #[must_use]
    pub fn new(nominee_user_id: Uuid, nominee_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            nominee_user_id,
            nominee_issuer,
        }
    }
}

impl Command for ListIncomingOrgTransfersCommand {
    type Result = Vec<OrgPendingTransfer>;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.nominee_user_id.is_nil() || self.nominee_issuer.trim().is_empty() {
            return Err(CommandError::validation(
                "invalid_principal",
                "Invalid principal",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ListIncomingOrgTransfersCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ListIncomingOrgTransfersCommand,
    ) -> Result<Vec<OrgPendingTransfer>, CommandError> {
        self.usecase
            .list_incoming_transfers_for_nominee(cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct ArchiveOrganizationCommand {
    id: Uuid,
    pub organization_id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
}

impl ArchiveOrganizationCommand {
    pub const KEY: &str = "archive_organization";
    #[must_use]
    pub fn new(organization_id: Uuid, actor_user_id: Uuid, actor_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
            actor_user_id,
            actor_issuer,
        }
    }
}

impl Command for ArchiveOrganizationCommand {
    type Result = OrgArchiveOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization_id.is_nil() || self.actor_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<ArchiveOrganizationCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ArchiveOrganizationCommand,
    ) -> Result<OrgArchiveOutcome, CommandError> {
        self.usecase
            .archive_organization(cmd.organization_id, cmd.actor_user_id, &cmd.actor_issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct UnarchiveOrganizationCommand {
    id: Uuid,
    pub organization_id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
}

impl UnarchiveOrganizationCommand {
    pub const KEY: &str = "unarchive_organization";
    #[must_use]
    pub fn new(organization_id: Uuid, actor_user_id: Uuid, actor_issuer: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
            actor_user_id,
            actor_issuer,
        }
    }
}

impl Command for UnarchiveOrganizationCommand {
    type Result = OrgUnarchiveOutcome;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization_id.is_nil() || self.actor_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<UnarchiveOrganizationCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: UnarchiveOrganizationCommand,
    ) -> Result<OrgUnarchiveOutcome, CommandError> {
        self.usecase
            .unarchive_organization(cmd.organization_id, cmd.actor_user_id, &cmd.actor_issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct CreateOrgSuccessionTransferCommand {
    id: Uuid,
    pub input: CreateOrgSuccessionTransferInput,
}

impl CreateOrgSuccessionTransferCommand {
    pub const KEY: &str = "create_org_succession_transfer";
    #[must_use]
    pub fn new(input: CreateOrgSuccessionTransferInput) -> Self {
        Self {
            id: Uuid::new_v4(),
            input,
        }
    }
}

impl Command for CreateOrgSuccessionTransferCommand {
    type Result = OrgPendingTransfer;
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.input.organization_id.is_nil() || self.input.nominee_user_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<CreateOrgSuccessionTransferCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: CreateOrgSuccessionTransferCommand,
    ) -> Result<OrgPendingTransfer, CommandError> {
        self.usecase
            .create_succession_transfer(cmd.input)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct CancelOrgSuccessionTransferCommand {
    id: Uuid,
    pub organization_id: Uuid,
    pub transfer_id: Uuid,
    pub actor_user_id: Uuid,
    pub actor_issuer: String,
    pub allow_hidden_initiator: bool,
}

impl CancelOrgSuccessionTransferCommand {
    pub const KEY: &str = "cancel_org_succession_transfer";
    #[must_use]
    pub fn new(
        organization_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: String,
        allow_hidden_initiator: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
            transfer_id,
            actor_user_id,
            actor_issuer,
            allow_hidden_initiator,
        }
    }
}

impl Command for CancelOrgSuccessionTransferCommand {
    type Result = ();
    fn command_id(&self) -> Uuid {
        self.id
    }
    fn command_type(&self) -> &'static str {
        Self::KEY
    }
    fn validate(&self) -> Result<(), CommandError> {
        if self.organization_id.is_nil() || self.transfer_id.is_nil() {
            return Err(CommandError::validation("invalid_input", "Invalid ID"));
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<CancelOrgSuccessionTransferCommand> for OrgLifecycleCommandHandler {
    async fn handle(&self, cmd: CancelOrgSuccessionTransferCommand) -> Result<(), CommandError> {
        self.usecase
            .cancel_succession_transfer(
                cmd.organization_id,
                cmd.transfer_id,
                cmd.actor_user_id,
                &cmd.actor_issuer,
                cmd.allow_hidden_initiator,
            )
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct AcceptOrgSuccessionTransferCommand {
    id: Uuid,
    pub transfer_id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl AcceptOrgSuccessionTransferCommand {
    pub const KEY: &str = "accept_org_succession_transfer";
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

impl Command for AcceptOrgSuccessionTransferCommand {
    type Result = OrgPendingTransfer;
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
impl CommandHandler<AcceptOrgSuccessionTransferCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: AcceptOrgSuccessionTransferCommand,
    ) -> Result<OrgPendingTransfer, CommandError> {
        self.usecase
            .accept_succession_transfer(cmd.transfer_id, cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct DeclineOrgSuccessionTransferCommand {
    id: Uuid,
    pub transfer_id: Uuid,
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
}

impl DeclineOrgSuccessionTransferCommand {
    pub const KEY: &str = "decline_org_succession_transfer";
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

impl Command for DeclineOrgSuccessionTransferCommand {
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
impl CommandHandler<DeclineOrgSuccessionTransferCommand> for OrgLifecycleCommandHandler {
    async fn handle(&self, cmd: DeclineOrgSuccessionTransferCommand) -> Result<(), CommandError> {
        self.usecase
            .decline_succession_transfer(cmd.transfer_id, cmd.nominee_user_id, &cmd.nominee_issuer)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct QueryOrgArchivedCommand {
    id: Uuid,
    pub organization_id: Uuid,
}

impl QueryOrgArchivedCommand {
    pub const KEY: &str = "query_org_archived";
    #[must_use]
    pub fn new(organization_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
        }
    }
}

impl Command for QueryOrgArchivedCommand {
    type Result = bool;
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
impl CommandHandler<QueryOrgArchivedCommand> for OrgLifecycleCommandHandler {
    async fn handle(&self, cmd: QueryOrgArchivedCommand) -> Result<bool, CommandError> {
        self.usecase
            .is_organization_archived(cmd.organization_id)
            .await
            .map_err(map_lifecycle_error)
    }
}

#[derive(Debug)]
pub struct ListOrgActiveAdminsCommand {
    id: Uuid,
    pub organization_id: Uuid,
}

impl ListOrgActiveAdminsCommand {
    pub const KEY: &str = "list_org_active_admins";
    #[must_use]
    pub fn new(organization_id: Uuid) -> Self {
        Self {
            id: Uuid::new_v4(),
            organization_id,
        }
    }
}

impl Command for ListOrgActiveAdminsCommand {
    type Result = Vec<OrgSuccessionCandidate>;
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
impl CommandHandler<ListOrgActiveAdminsCommand> for OrgLifecycleCommandHandler {
    async fn handle(
        &self,
        cmd: ListOrgActiveAdminsCommand,
    ) -> Result<Vec<OrgSuccessionCandidate>, CommandError> {
        self.usecase
            .list_active_admins(cmd.organization_id)
            .await
            .map_err(map_lifecycle_error)
    }
}

/// Request DTO for `POST /hive/api/organizations/{organization_id}/succession-transfers`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateOrgSuccessionTransferRequest {
    pub nominee_user_id: Uuid,
    pub nominee_issuer: String,
    #[serde(default)]
    pub nominee_email: Option<String>,
    pub target_role: OrgTransferRole,
}

#[cfg(test)]
mod tests {
    use super::{
        map_lifecycle_error, AcceptOrgSuccessionTransferCommand, ArchiveOrganizationCommand,
        AssessOrgResponsibilitiesCommand, CancelOrgSuccessionTransferCommand,
        CreateOrgSuccessionTransferCommand, DeclineOrgSuccessionTransferCommand,
        ListIncomingOrgTransfersCommand, ListOrgActiveAdminsCommand, OrgLifecycleCommandHandler,
        OrgLifecycleErrorMapper, QueryOrgArchivedCommand, UnarchiveOrganizationCommand,
    };
    use crate::usecase::account_lifecycle::OrganizationLifecycleUseCase;
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use hive_domain::port::account_lifecycle::{
        CreateOrgSuccessionTransferInput, ManifestoOrgArchiveClient, OrgLifecycleError,
        OrgPendingTransfer, OrgResponsibilityItem, OrgSuccessionCandidate, OrgTransferRole,
        OrganizationLifecycleRepository,
    };
    use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};
    use std::sync::Arc;
    use uuid::Uuid;

    struct StubRepo;

    #[async_trait]
    impl OrganizationLifecycleRepository for StubRepo {
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<OrgResponsibilityItem>, OrgLifecycleError> {
            Ok(Vec::new())
        }
        async fn list_pending_transfers_by_initiator(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
            Ok(Vec::new())
        }
        async fn list_incoming_transfers_for_nominee(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
            Ok(Vec::new())
        }
        async fn organization_exists(&self, _: Uuid) -> Result<bool, OrgLifecycleError> {
            Ok(true)
        }
        async fn archive_organization(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<DateTime<Utc>, OrgLifecycleError> {
            Ok(Utc::now())
        }
        async fn unarchive_organization(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn create_succession_transfer(
            &self,
            _: CreateOrgSuccessionTransferInput,
        ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
            Err(OrgLifecycleError::NotFound)
        }
        async fn cancel_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn accept_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
            Err(OrgLifecycleError::NotFound)
        }
        async fn decline_succession_transfer(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn apply_account_erasure(&self, _: Uuid, _: &str) -> Result<(), OrgLifecycleError> {
            Ok(())
        }
        async fn is_organization_archived(&self, _: Uuid) -> Result<bool, OrgLifecycleError> {
            Ok(true)
        }
        async fn list_active_admins(
            &self,
            _: Uuid,
        ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError> {
            Ok(Vec::new())
        }
    }

    struct StubCascade;

    #[async_trait]
    impl ManifestoOrgArchiveClient for StubCascade {
        async fn archive_organization_projects(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<Uuid>, OrgLifecycleError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn maps_all_lifecycle_errors_and_rejects_invalid_commands() {
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::NotFound),
            CommandError::Business { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::PermissionDenied),
            CommandError::Authentication { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::InvalidInput("x".into())),
            CommandError::Validation { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::TransferAlreadyEffective),
            CommandError::Business { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::Conflict("x".into())),
            CommandError::Business { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::CascadeUnavailable),
            CommandError::Infrastructure { .. }
        ));
        assert!(matches!(
            map_lifecycle_error(OrgLifecycleError::Unavailable),
            CommandError::Infrastructure { .. }
        ));
        let mapped = OrgLifecycleErrorMapper.map_error(Box::new(std::io::Error::other("boom")));
        assert!(matches!(mapped, CommandError::Infrastructure { .. }));

        assert!(
            AssessOrgResponsibilitiesCommand::new(Uuid::nil(), "https://iam".into())
                .validate()
                .is_err()
        );
        assert!(
            ListIncomingOrgTransfersCommand::new(Uuid::nil(), "https://iam".into())
                .validate()
                .is_err()
        );
        assert!(
            ArchiveOrganizationCommand::new(Uuid::nil(), Uuid::new_v4(), "https://iam".into())
                .validate()
                .is_err()
        );
        assert!(UnarchiveOrganizationCommand::new(
            Uuid::nil(),
            Uuid::new_v4(),
            "https://iam".into()
        )
        .validate()
        .is_err());
        assert!(
            CreateOrgSuccessionTransferCommand::new(CreateOrgSuccessionTransferInput {
                organization_id: Uuid::nil(),
                initiator_user_id: Uuid::new_v4(),
                initiator_issuer: "https://iam".into(),
                nominee_user_id: Uuid::new_v4(),
                nominee_issuer: "https://iam".into(),
                nominee_email: None,
                target_role: OrgTransferRole::Owner,
            })
            .validate()
            .is_err()
        );
        assert!(CancelOrgSuccessionTransferCommand::new(
            Uuid::nil(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            "https://iam".into(),
            false
        )
        .validate()
        .is_err());
        assert!(AcceptOrgSuccessionTransferCommand::new(
            Uuid::nil(),
            Uuid::new_v4(),
            "https://iam".into()
        )
        .validate()
        .is_err());
        assert!(DeclineOrgSuccessionTransferCommand::new(
            Uuid::nil(),
            Uuid::new_v4(),
            "https://iam".into()
        )
        .validate()
        .is_err());
        assert!(QueryOrgArchivedCommand::new(Uuid::nil())
            .validate()
            .is_err());
        assert!(ListOrgActiveAdminsCommand::new(Uuid::nil())
            .validate()
            .is_err());
    }

    #[tokio::test]
    async fn executes_all_hive_lifecycle_commands() {
        let uc = Arc::new(OrganizationLifecycleUseCase::new(
            Arc::new(StubRepo),
            Arc::new(StubCascade),
        ));
        let handler = OrgLifecycleCommandHandler::new(uc);
        let (org_id, uid, tid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let iss = "https://iam.test".to_owned();

        let c1 = ListIncomingOrgTransfersCommand::new(uid, iss.clone());
        assert_eq!(c1.command_type(), ListIncomingOrgTransfersCommand::KEY);
        assert!(!c1.command_id().is_nil());
        c1.validate().expect("valid");
        assert!(matches!(
            handler.handle(c1).await.expect("list").as_slice(),
            []
        ));

        let c2 = DeclineOrgSuccessionTransferCommand::new(tid, uid, iss.clone());
        assert_eq!(c2.command_type(), DeclineOrgSuccessionTransferCommand::KEY);
        assert!(!c2.command_id().is_nil());
        c2.validate().expect("valid");
        handler.handle(c2).await.expect("decline");

        let c3 = QueryOrgArchivedCommand::new(org_id);
        assert_eq!(c3.command_type(), QueryOrgArchivedCommand::KEY);
        assert!(!c3.command_id().is_nil());
        c3.validate().expect("valid");
        assert!(handler.handle(c3).await.expect("archived"));

        let c4 = ListOrgActiveAdminsCommand::new(org_id);
        assert_eq!(c4.command_type(), ListOrgActiveAdminsCommand::KEY);
        assert!(!c4.command_id().is_nil());
        c4.validate().expect("valid");
        assert!(matches!(
            handler.handle(c4).await.expect("admins").as_slice(),
            []
        ));

        let c5 = AssessOrgResponsibilitiesCommand::new(uid, iss.clone());
        assert!(!c5.command_id().is_nil());
        assert_eq!(c5.command_type(), AssessOrgResponsibilitiesCommand::KEY);
        assert!(matches!(
            handler.handle(c5).await.expect("assess").as_slice(),
            []
        ));

        let c6 = ArchiveOrganizationCommand::new(org_id, uid, iss.clone());
        assert!(!c6.command_id().is_nil());
        assert_eq!(c6.command_type(), ArchiveOrganizationCommand::KEY);
        handler.handle(c6).await.expect("archive");

        let c7 = UnarchiveOrganizationCommand::new(org_id, uid, iss.clone());
        assert!(!c7.command_id().is_nil());
        assert_eq!(c7.command_type(), UnarchiveOrganizationCommand::KEY);
        handler.handle(c7).await.expect("unarchive");

        let c8 = CancelOrgSuccessionTransferCommand::new(org_id, tid, uid, iss, false);
        assert!(!c8.command_id().is_nil());
        assert_eq!(c8.command_type(), CancelOrgSuccessionTransferCommand::KEY);
        handler.handle(c8).await.expect("cancel");
    }
}
