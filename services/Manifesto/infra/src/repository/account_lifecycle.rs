//! PostgreSQL RLS-scoped repository for Manifesto archival, succession transfers, and STORY-016 contributions (ADR 0425).

mod archival;
mod contributions;
mod transfers;

use async_trait::async_trait;
use manifesto_domain::port::repository::account_lifecycle::{
    ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode, BulkUnarchiveOutcome,
    CreateContributionInput, CreateProjectSuccessionTransferInput, CustodyPurgeBatch,
    PrivateMaterialAuthorEntry, ProjectContributionView, ProjectLifecycleError,
    ProjectLifecycleRepository, ProjectPendingTransfer, ProjectResponsibilityItem,
    ProjectSuccessionCandidate, UnarchiveProjectOutcome,
};
use manifesto_events::ManifestoDomainEvent;
use rustycog::outbox::OutboxRecorder;
use sea_orm::{DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

fn sql<const N: usize>(query: &str, values: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, query, values)
}

fn unavailable<E: std::fmt::Display>(err: E) -> ProjectLifecycleError {
    tracing::warn!(error = %err, "Manifesto lifecycle storage error");
    ProjectLifecycleError::Unavailable
}

fn col<T: sea_orm::TryGetable>(row: &QueryResult, name: &str) -> Result<T, ProjectLifecycleError> {
    row.try_get("", name).map_err(unavailable)
}

fn random_token_digest() -> String {
    let raw = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn set_user_rls(
    txn: &DatabaseTransaction,
    user_id: Uuid,
    issuer: &str,
) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_rls_setting(txn, "app.current_user_id", &user_id.to_string())
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    tenant_vault::set_rls_setting(txn, "app.current_issuer", issuer)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)?;
    Ok(())
}

async fn set_project_rls(
    txn: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_project_scope(txn, project_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

async fn set_org_rls(txn: &DatabaseTransaction, org_id: Uuid) -> Result<(), ProjectLifecycleError> {
    tenant_vault::set_org_scope(txn, org_id)
        .await
        .map_err(|_| ProjectLifecycleError::Unavailable)
}

/// Install both `app.current_project_id` and the owner RLS key (`app.current_org_id`
/// or `app.current_user_id`) required by `projects_tenant_update` `WITH CHECK`.
async fn set_project_owner_rls(
    txn: &DatabaseTransaction,
    project_id: Uuid,
    owner_type: &str,
    owner_id: Uuid,
) -> Result<(), ProjectLifecycleError> {
    set_project_rls(txn, project_id).await?;
    match owner_type {
        "organization" => set_org_rls(txn, owner_id).await,
        "personal" => {
            tenant_vault::set_rls_setting(txn, "app.current_user_id", &owner_id.to_string())
                .await
                .map_err(|_| ProjectLifecycleError::Unavailable)
        }
        _ => Err(ProjectLifecycleError::Unavailable),
    }
}

async fn record_outbox_event(
    txn: &DatabaseTransaction,
    event: &ManifestoDomainEvent,
) -> Result<(), ProjectLifecycleError> {
    OutboxRecorder::new()
        .record(txn, event)
        .await
        .map_err(unavailable)?;
    Ok(())
}

/// PostgreSQL implementation of [`ProjectLifecycleRepository`].
#[derive(Clone)]
pub struct PostgresProjectLifecycleRepository {
    db: Arc<DatabaseConnection>,
    wake: Option<authorization_journal::wake::WakePublisher>,
}

impl PostgresProjectLifecycleRepository {
    #[must_use]
    pub const fn new(
        db: Arc<DatabaseConnection>,
        wake: Option<authorization_journal::wake::WakePublisher>,
    ) -> Self {
        Self { db, wake }
    }

    pub(self) async fn notify_wake(&self) {
        if let Some(ref wake) = self.wake {
            wake.signal_and_await_local(std::time::Duration::from_millis(50))
                .await;
        }
    }
}

#[async_trait]
impl ProjectLifecycleRepository for PostgresProjectLifecycleRepository {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
        org_admins_by_org: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
    ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
        transfers::assess_responsibilities(&self.db, user_id, issuer, org_admins_by_org).await
    }

    async fn list_user_organization_ids(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
        transfers::list_user_organization_ids(&self.db, user_id).await
    }

    async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
        transfers::list_transfers_by_user(&self.db, user_id, issuer, false).await
    }

    async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
        transfers::list_transfers_by_user(&self.db, nominee_user_id, nominee_issuer, true).await
    }

    async fn create_succession_transfer(
        &self,
        input: CreateProjectSuccessionTransferInput,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
        transfers::create_succession_transfer(&self.db, input).await
    }

    async fn create_bulk_succession_transfers(
        &self,
        project_ids: &[Uuid],
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
        nominee_email: Option<&str>,
    ) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError> {
        transfers::create_bulk_succession_transfers(
            &self.db,
            project_ids,
            initiator_user_id,
            initiator_issuer,
            nominee_user_id,
            nominee_issuer,
            nominee_email,
        )
        .await
    }

    async fn cancel_succession_transfer(
        &self,
        project_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), ProjectLifecycleError> {
        transfers::cancel_succession_transfer(
            &self.db,
            project_id,
            transfer_id,
            actor_user_id,
            actor_issuer,
            allow_hidden_initiator,
        )
        .await
    }

    async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
        let out = transfers::accept_succession_transfer(
            &self.db,
            transfer_id,
            nominee_user_id,
            nominee_issuer,
        )
        .await?;
        self.notify_wake().await;
        Ok(out)
    }

    async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), ProjectLifecycleError> {
        transfers::decline_succession_transfer(
            &self.db,
            transfer_id,
            nominee_user_id,
            nominee_issuer,
        )
        .await
    }

    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
        let ids = archival::archive_organization_projects(
            &self.db,
            organization_id,
            actor_user_id,
            actor_issuer,
        )
        .await?;
        self.notify_wake().await;
        Ok(ids)
    }

    async fn list_archived_org_projects(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError> {
        archival::list_archived_org_projects(&self.db, organization_id).await
    }

    async fn project_unarchive_meta(
        &self,
        project_id: Uuid,
    ) -> Result<Option<(String, Option<Uuid>, String)>, ProjectLifecycleError> {
        archival::project_unarchive_meta(&self.db, project_id).await
    }

    async fn unarchive_project(
        &self,
        project_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
        let out = archival::unarchive_project(
            &self.db,
            project_id,
            actor_user_id,
            actor_issuer,
            has_public_step_up,
        )
        .await?;
        self.notify_wake().await;
        Ok(out)
    }

    async fn unarchive_organization_projects(
        &self,
        organization_id: Uuid,
        mode: BulkUnarchiveMode,
        selected_project_ids: &[Uuid],
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
        let out = archival::unarchive_organization_projects(
            &self.db,
            organization_id,
            mode,
            selected_project_ids,
            actor_user_id,
            actor_issuer,
            has_public_step_up,
        )
        .await?;
        self.notify_wake().await;
        Ok(out)
    }

    async fn list_contributions(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError> {
        contributions::list_contributions(&self.db, project_id).await
    }

    async fn create_contribution(
        &self,
        input: CreateContributionInput,
    ) -> Result<ProjectContributionView, ProjectLifecycleError> {
        contributions::create_contribution(&self.db, input).await
    }

    async fn incorporate_contribution(
        &self,
        project_id: Uuid,
        contribution_id: Uuid,
    ) -> Result<ProjectContributionView, ProjectLifecycleError> {
        contributions::incorporate_contribution(&self.db, project_id, contribution_id).await
    }

    async fn record_private_material_authors(
        &self,
        entries: &[PrivateMaterialAuthorEntry],
    ) -> Result<(), ProjectLifecycleError> {
        contributions::record_private_material_authors(&self.db, entries).await
    }

    async fn is_private_material_erased(
        &self,
        project_id: Uuid,
        record_id: Uuid,
    ) -> Result<bool, ProjectLifecycleError> {
        contributions::is_private_material_erased(&self.db, project_id, record_id).await
    }

    async fn list_unerased_private_materials(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<CustodyPurgeBatch>, ProjectLifecycleError> {
        contributions::list_unerased_private_materials(&self.db, user_id, issuer).await
    }

    async fn mark_private_materials_erased(
        &self,
        organization_id: Uuid,
        project_id: Uuid,
        record_ids: &[Uuid],
    ) -> Result<(), ProjectLifecycleError> {
        contributions::mark_private_materials_erased(
            &self.db,
            organization_id,
            project_id,
            record_ids,
        )
        .await
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ProjectLifecycleError> {
        contributions::apply_account_erasure(&self.db, user_id, issuer).await?;
        self.notify_wake().await;
        Ok(())
    }
}
