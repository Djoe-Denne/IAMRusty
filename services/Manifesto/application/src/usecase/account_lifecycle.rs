//! Application use case for Manifesto project responsibilities, succession transfers, unarchival, and STORY-016 erasure (ADR 0425).

use manifesto_domain::port::repository::account_lifecycle::{
    ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode, BulkUnarchiveOutcome,
    CreateContributionInput, CreateProjectSuccessionTransferInput, ProjectContributionView,
    ProjectLifecycleError, ProjectLifecycleRepository, ProjectPendingTransfer,
    ProjectResponsibilityItem, ProjectSuccessionCandidate, UnarchiveProjectOutcome,
};
use manifesto_domain::port::service::{OrganizationDirectory, ProjectCustody, ProjectScope};
use rustycog::permission::{PrincipalPolicy, PrincipalRef};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

/// Coordinates Manifesto project responsibilities, ADR 0314 §5 platform-issuer transfers,
/// parent-organization unarchive guards (`STORY-018`), and `STORY-016` contribution & custody erasure.
pub struct ProjectLifecycleUseCase {
    repo: Arc<dyn ProjectLifecycleRepository>,
    policy: Arc<PrincipalPolicy>,
    directory: Option<Arc<dyn OrganizationDirectory>>,
    custody: Option<Arc<dyn ProjectCustody>>,
}

impl ProjectLifecycleUseCase {
    #[must_use]
    pub const fn new(
        repo: Arc<dyn ProjectLifecycleRepository>,
        policy: Arc<PrincipalPolicy>,
        directory: Option<Arc<dyn OrganizationDirectory>>,
        custody: Option<Arc<dyn ProjectCustody>>,
    ) -> Self {
        Self {
            repo,
            policy,
            directory,
            custody,
        }
    }

    fn require_platform_principal(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Uuid, ProjectLifecycleError> {
        let principal = PrincipalRef::new(issuer.to_owned(), user_id)
            .map_err(|_| ProjectLifecycleError::InvalidInput("Invalid principal".into()))?;
        self.policy
            .platform_user_id(&principal)
            .map_err(|_| ProjectLifecycleError::PermissionDenied)
    }

    /// Assess project responsibilities and fetch platform-issuer org-admin suggestions from Hive (`STORY-015`/`STORY-017`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if the caller is not a platform principal or storage fails.
    pub async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
        let platform_id = self.require_platform_principal(user_id, issuer)?;
        let org_ids = self.repo.list_user_organization_ids(platform_id).await?;
        let mut org_admins_by_org: BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>> =
            BTreeMap::new();
        if let Some(ref directory) = self.directory {
            for org_id in org_ids {
                if let Ok(admins) = directory.list_active_admins(org_id).await {
                    // ADR 0314 §5: filter Manifesto suggestions strictly to platform-issuer principals.
                    let filtered: Vec<ProjectSuccessionCandidate> = admins
                        .into_iter()
                        .filter(|c| {
                            PrincipalRef::new(c.issuer.clone(), c.user_id)
                                .ok()
                                .and_then(|p| self.policy.platform_user_id(&p).ok())
                                .is_some()
                        })
                        .map(|c| ProjectSuccessionCandidate {
                            user_id: c.user_id,
                            issuer: c.issuer,
                            display_label: c.display_label,
                            is_organization_admin: c.is_organization_admin,
                        })
                        .collect();
                    org_admins_by_org.insert(org_id, filtered);
                }
            }
        }
        self.repo
            .assess_responsibilities(platform_id, issuer, &org_admins_by_org)
            .await
    }

    /// List pending project succession transfers initiated by `user_id`/`issuer`.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if storage fails.
    pub async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
        self.repo
            .list_pending_transfers_by_initiator(user_id, issuer)
            .await
    }

    /// List incoming pending project succession transfers awaiting acceptance by `nominee`.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if storage fails.
    pub async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<ProjectPendingTransfer>, ProjectLifecycleError> {
        self.repo
            .list_incoming_transfers_for_nominee(nominee_user_id, nominee_issuer)
            .await
    }

    /// Create a single 14-day project ownership succession transfer (platform-issuer enforced per ADR 0314 §5).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] on foreign issuer, invalid nominee, permission denial, or conflict.
    pub async fn create_succession_transfer(
        &self,
        input: CreateProjectSuccessionTransferInput,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
        self.require_platform_principal(input.initiator_user_id, &input.initiator_issuer)?;
        self.require_platform_principal(input.nominee_user_id, &input.nominee_issuer)?;
        self.repo.create_succession_transfer(input).await
    }

    /// Bulk-nominate a single platform-issuer successor across eligible projects without existing pending relays (`STORY-017 E4`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] on foreign issuer, invalid nominee, or storage failure.
    pub async fn create_bulk_succession_transfers(
        &self,
        project_ids: &[Uuid],
        initiator_user_id: Uuid,
        initiator_issuer: &str,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
        nominee_email: Option<&str>,
    ) -> Result<BulkProjectTransferOutcome, ProjectLifecycleError> {
        self.require_platform_principal(initiator_user_id, initiator_issuer)?;
        self.require_platform_principal(nominee_user_id, nominee_issuer)?;
        if project_ids.is_empty() || project_ids.len() > 100 {
            return Err(ProjectLifecycleError::InvalidInput(
                "Select between 1 and 100 projects for bulk nomination".into(),
            ));
        }
        self.repo
            .create_bulk_succession_transfers(
                project_ids,
                initiator_user_id,
                initiator_issuer,
                nominee_user_id,
                nominee_issuer,
                nominee_email,
            )
            .await
    }

    /// Cancel a pending project succession transfer without unarchiving the project.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError::TransferAlreadyEffective`] if already accepted.
    pub async fn cancel_succession_transfer(
        &self,
        project_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), ProjectLifecycleError> {
        self.repo
            .cancel_succession_transfer(
                project_id,
                transfer_id,
                actor_user_id,
                actor_issuer,
                allow_hidden_initiator,
            )
            .await
    }

    /// Accept a pending project succession transfer as the designated platform-issuer nominee.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if missing, expired, foreign issuer, or already resolved.
    pub async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<ProjectPendingTransfer, ProjectLifecycleError> {
        self.require_platform_principal(nominee_user_id, nominee_issuer)?;
        self.repo
            .accept_succession_transfer(transfer_id, nominee_user_id, nominee_issuer)
            .await
    }

    /// Decline a pending project succession transfer as the designated nominee.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if missing or already resolved.
    pub async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), ProjectLifecycleError> {
        self.repo
            .decline_succession_transfer(transfer_id, nominee_user_id, nominee_issuer)
            .await
    }

    /// Synchronously archive all non-archived projects in `organization_id` (`archive_reason = organization_archive`)
    /// and clear pending project plan relays (`STORY-017 E5`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if storage fails.
    pub async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
        self.repo
            .archive_organization_projects(organization_id, actor_user_id, actor_issuer)
            .await
    }

    /// List archived projects under `organization_id` with `archive_reason` and bulk-reopen eligibility (`STORY-018`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if storage fails.
    pub async fn list_archived_org_projects(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<ArchivedOrgProjectItem>, ProjectLifecycleError> {
        self.repo.list_archived_org_projects(organization_id).await
    }

    /// Explicitly unarchive a single project after checking its parent organization is active
    /// and enforcing `make_project_public` step-up if `visibility == public` (`STORY-018`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError::ParentOrganizationArchived`] if the parent org is still archived,
    /// or [`ProjectLifecycleError::PublicReopenRequiresStepUp`] if public without fresh step-up.
    pub async fn unarchive_project(
        &self,
        project_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
        let Some((status, org_id, visibility)) =
            self.repo.project_unarchive_meta(project_id).await?
        else {
            return Err(ProjectLifecycleError::NotFound);
        };
        if status != "archived" {
            return Err(ProjectLifecycleError::Conflict(
                "Project is not archived".into(),
            ));
        }
        if let Some(oid) = org_id {
            let Some(ref directory) = self.directory else {
                return Err(ProjectLifecycleError::Unavailable);
            };
            let org_archived = directory
                .is_organization_archived(oid)
                .await
                .map_err(|_| ProjectLifecycleError::Unavailable)?;
            if org_archived {
                return Err(ProjectLifecycleError::ParentOrganizationArchived);
            }
        }
        if visibility == "public" && !has_public_step_up {
            return Err(ProjectLifecycleError::PublicReopenRequiresStepUp);
        }
        self.repo
            .unarchive_project(project_id, actor_user_id, actor_issuer, has_public_step_up)
            .await
    }

    /// Bulk-unarchive archived organization projects (`selected` or `all_eligible`, never touching `independent` in `all_eligible`, `STORY-018 E3`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError::ParentOrganizationArchived`] if the organization is still archived.
    pub async fn unarchive_organization_projects(
        &self,
        organization_id: Uuid,
        mode: BulkUnarchiveMode,
        selected_project_ids: &[Uuid],
        actor_user_id: Uuid,
        actor_issuer: &str,
        has_public_step_up: bool,
    ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
        let Some(ref directory) = self.directory else {
            return Err(ProjectLifecycleError::Unavailable);
        };
        let org_archived = directory
            .is_organization_archived(organization_id)
            .await
            .map_err(|_| ProjectLifecycleError::Unavailable)?;
        if org_archived {
            return Err(ProjectLifecycleError::ParentOrganizationArchived);
        }
        self.repo
            .unarchive_organization_projects(
                organization_id,
                mode,
                selected_project_ids,
                actor_user_id,
                actor_issuer,
                has_public_step_up,
            )
            .await
    }

    /// List contributions (`STORY-016`) for `project_id`.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] if storage fails.
    pub async fn list_contributions(
        &self,
        project_id: Uuid,
    ) -> Result<Vec<ProjectContributionView>, ProjectLifecycleError> {
        self.repo.list_contributions(project_id).await
    }

    /// Create a message, reply, draft, proposal, or incorporated contribution (`STORY-016`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError`] on validation or storage error.
    pub async fn create_contribution(
        &self,
        input: CreateContributionInput,
    ) -> Result<ProjectContributionView, ProjectLifecycleError> {
        self.require_platform_principal(input.author_user_id, &input.author_issuer)?;
        self.repo.create_contribution(input).await
    }

    /// Mark an unincorporated draft/proposal as incorporated shared project work (`STORY-016`).
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError::NotFound`] if the contribution does not exist or was erased.
    pub async fn incorporate_contribution(
        &self,
        project_id: Uuid,
        contribution_id: Uuid,
    ) -> Result<ProjectContributionView, ProjectLifecycleError> {
        self.repo
            .incorporate_contribution(project_id, contribution_id)
            .await
    }

    /// Idempotently apply definitive account erasure across Manifesto contributions,
    /// project memberships/transfers, and encrypted `private-content` in Hive custody (`STORY-016`).
    ///
    /// Two-phase durability: encrypted custody records are purged in Hive BEFORE marking
    /// `manifesto_private_material_authors.erased_at` so transient custody failures retry cleanly.
    ///
    /// # Errors
    /// Returns [`ProjectLifecycleError::Unavailable`] if Manifesto storage or Hive custody purge fails.
    pub async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), ProjectLifecycleError> {
        self.require_platform_principal(user_id, issuer)?;
        let purge_batches = self
            .repo
            .list_unerased_private_materials(user_id, issuer)
            .await?;
        if !purge_batches.is_empty() {
            let Some(ref custody) = self.custody else {
                return Err(ProjectLifecycleError::Unavailable);
            };
            let actor = PrincipalRef::new(issuer.to_owned(), user_id)
                .map_err(|_| ProjectLifecycleError::InvalidInput("Invalid principal".into()))?;
            for batch in purge_batches {
                let scope = ProjectScope {
                    organization: batch.organization_id,
                    project: batch.project_id,
                    revision: batch.revision,
                    actor: &actor,
                };
                custody
                    .erase_records(scope, &batch.record_ids)
                    .await
                    .map_err(|_| ProjectLifecycleError::Unavailable)?;
                self.repo
                    .mark_private_materials_erased(
                        batch.organization_id,
                        batch.project_id,
                        &batch.record_ids,
                    )
                    .await?;
            }
        }
        self.repo.apply_account_erasure(user_id, issuer).await
    }
}

#[cfg(test)]
mod tests {
    use super::ProjectLifecycleUseCase;
    use async_trait::async_trait;
    use manifesto_domain::port::repository::account_lifecycle::{
        ArchivedOrgProjectItem, BulkProjectTransferOutcome, BulkUnarchiveMode,
        BulkUnarchiveOutcome, CreateContributionInput, CreateProjectSuccessionTransferInput,
        CustodyPurgeBatch, PrivateMaterialAuthorEntry, ProjectContributionView,
        ProjectLifecycleError, ProjectLifecycleRepository, ProjectPendingTransfer,
        ProjectResponsibilityItem, ProjectSuccessionCandidate, UnarchiveProjectOutcome,
    };
    use manifesto_domain::port::service::{
        DirectoryVerdict, MaterialPart, MaterialPurpose, OrgAdminCandidate, OrganizationDirectory,
        ProjectCustody, ProjectScope,
    };
    use rustycog::core::error::DomainError;
    use rustycog::permission::{Permission, PrincipalPolicy, PrincipalRef};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use uuid::Uuid;

    struct StubDir {
        org_archived: bool,
        admins: Vec<OrgAdminCandidate>,
    }

    #[async_trait]
    impl OrganizationDirectory for StubDir {
        async fn project_reads(
            &self,
            _: Uuid,
            _: &PrincipalRef,
        ) -> Result<Option<BTreeSet<Uuid>>, DomainError> {
            Ok(None)
        }
        async fn decision(
            &self,
            _: Uuid,
            _: &PrincipalRef,
            _: Option<Uuid>,
            _: Permission,
        ) -> Result<DirectoryVerdict, DomainError> {
            Ok(DirectoryVerdict::Independent)
        }
        async fn is_organization_archived(&self, _: Uuid) -> Result<bool, DomainError> {
            Ok(self.org_archived)
        }
        async fn list_active_admins(&self, _: Uuid) -> Result<Vec<OrgAdminCandidate>, DomainError> {
            Ok(self.admins.clone())
        }
    }

    struct StubCustody(Arc<AtomicUsize>);

    #[async_trait]
    impl ProjectCustody for StubCustody {
        async fn prepare(&self, _: ProjectScope<'_>, _: Uuid, _: &str) -> Result<(), DomainError> {
            Ok(())
        }
        async fn settle(&self, _: ProjectScope<'_>, _: Uuid, _: bool) -> Result<(), DomainError> {
            Ok(())
        }
        async fn recover(&self, _: ProjectScope<'_>, _: Uuid) -> Result<String, DomainError> {
            Ok(String::new())
        }
        async fn append(
            &self,
            _: ProjectScope<'_>,
            _: &[MaterialPart<'_>],
        ) -> Result<(), DomainError> {
            Ok(())
        }
        async fn read_part(
            &self,
            _: ProjectScope<'_>,
            _: Uuid,
            _: MaterialPurpose,
        ) -> Result<String, DomainError> {
            Ok(String::new())
        }
        async fn erase_records(
            &self,
            _: ProjectScope<'_>,
            records: &[Uuid],
        ) -> Result<usize, DomainError> {
            self.0.fetch_add(records.len(), Ordering::SeqCst);
            Ok(records.len())
        }
    }

    struct StubRepo {
        meta: Option<(String, Option<Uuid>, String)>,
        purge_batches: Vec<CustodyPurgeBatch>,
        seen_org_admins: Arc<std::sync::Mutex<Vec<Uuid>>>,
    }

    #[async_trait]
    impl ProjectLifecycleRepository for StubRepo {
        async fn assess_responsibilities(
            &self,
            _: Uuid,
            _: &str,
            org_admins: &BTreeMap<Uuid, Vec<ProjectSuccessionCandidate>>,
        ) -> Result<Vec<ProjectResponsibilityItem>, ProjectLifecycleError> {
            {
                let mut lock = self.seen_org_admins.lock().expect("lock");
                for list in org_admins.values() {
                    lock.extend(list.iter().map(|c| c.user_id));
                }
            }
            Ok(Vec::new())
        }
        async fn list_user_organization_ids(
            &self,
            _: Uuid,
        ) -> Result<Vec<Uuid>, ProjectLifecycleError> {
            Ok(vec![Uuid::new_v4()])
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
            Err(ProjectLifecycleError::Unavailable)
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
            Err(ProjectLifecycleError::Unavailable)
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
            Ok(self.meta.clone())
        }
        async fn unarchive_project(
            &self,
            project_id: Uuid,
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<UnarchiveProjectOutcome, ProjectLifecycleError> {
            Ok(UnarchiveProjectOutcome {
                project_id,
                status: "active".into(),
                visibility: "private".into(),
            })
        }
        async fn unarchive_organization_projects(
            &self,
            organization_id: Uuid,
            _: BulkUnarchiveMode,
            _: &[Uuid],
            _: Uuid,
            _: &str,
            _: bool,
        ) -> Result<BulkUnarchiveOutcome, ProjectLifecycleError> {
            Ok(BulkUnarchiveOutcome {
                organization_id,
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
            Err(ProjectLifecycleError::Unavailable)
        }
        async fn incorporate_contribution(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<ProjectContributionView, ProjectLifecycleError> {
            Err(ProjectLifecycleError::Unavailable)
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
            Ok(self.purge_batches.clone())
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

    #[tokio::test]
    async fn unarchive_refuses_archived_parent_org_and_public_without_step_up() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let org_id = Uuid::new_v4();
        let uc = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "public".into())),
                purge_batches: Vec::new(),
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy.clone(),
            Some(Arc::new(StubDir {
                org_archived: true,
                admins: Vec::new(),
            })),
            None,
        );
        assert_eq!(
            uc.unarchive_project(Uuid::new_v4(), Uuid::new_v4(), "https://iam.test", true)
                .await
                .unwrap_err(),
            ProjectLifecycleError::ParentOrganizationArchived
        );

        let uc_active_org = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "public".into())),
                purge_batches: Vec::new(),
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy,
            Some(Arc::new(StubDir {
                org_archived: false,
                admins: Vec::new(),
            })),
            None,
        );
        assert_eq!(
            uc_active_org
                .unarchive_project(Uuid::new_v4(), Uuid::new_v4(), "https://iam.test", false)
                .await
                .unwrap_err(),
            ProjectLifecycleError::PublicReopenRequiresStepUp
        );
    }

    #[tokio::test]
    async fn platform_issuer_filter_and_custody_purge_work_as_contracted() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let platform_admin = Uuid::new_v4();
        let foreign_admin = Uuid::new_v4();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let purged = Arc::new(AtomicUsize::new(0));
        let uc = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: None,
                purge_batches: vec![CustodyPurgeBatch {
                    organization_id: Uuid::new_v4(),
                    project_id: Uuid::new_v4(),
                    revision: 1,
                    record_ids: vec![Uuid::new_v4(), Uuid::new_v4()],
                }],
                seen_org_admins: seen.clone(),
            }),
            policy,
            Some(Arc::new(StubDir {
                org_archived: false,
                admins: vec![
                    OrgAdminCandidate {
                        user_id: platform_admin,
                        issuer: "https://iam.test".into(),
                        display_label: None,
                        is_organization_admin: true,
                    },
                    OrgAdminCandidate {
                        user_id: foreign_admin,
                        issuer: "https://external-org.test".into(),
                        display_label: None,
                        is_organization_admin: true,
                    },
                ],
            })),
            Some(Arc::new(StubCustody(purged.clone()))),
        );

        uc.assess_responsibilities(Uuid::new_v4(), "https://iam.test")
            .await
            .expect("assess ok");
        assert_eq!(*seen.lock().expect("lock"), vec![platform_admin]);

        // Foreign nominee rejected per ADR 0314 §5.
        assert_eq!(
            uc.create_succession_transfer(CreateProjectSuccessionTransferInput {
                project_id: Uuid::new_v4(),
                initiator_user_id: Uuid::new_v4(),
                initiator_issuer: "https://iam.test".into(),
                nominee_user_id: foreign_admin,
                nominee_issuer: "https://external-org.test".into(),
                nominee_email: None,
            })
            .await
            .unwrap_err(),
            ProjectLifecycleError::PermissionDenied
        );

        uc.apply_account_erasure(Uuid::new_v4(), "https://iam.test")
            .await
            .expect("erasure ok");
        assert_eq!(purged.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn erasure_and_org_unarchive_fail_closed_when_custody_or_directory_missing() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let org_id = Uuid::new_v4();
        let uc = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "private".into())),
                purge_batches: vec![CustodyPurgeBatch {
                    organization_id: org_id,
                    project_id: Uuid::new_v4(),
                    revision: 1,
                    record_ids: vec![Uuid::new_v4()],
                }],
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy,
            None,
            None,
        );
        // S-6 / C-7: missing directory fails closed on org-scoped unarchive.
        assert_eq!(
            uc.unarchive_project(Uuid::new_v4(), Uuid::new_v4(), "https://iam.test", false)
                .await
                .unwrap_err(),
            ProjectLifecycleError::Unavailable
        );
        assert_eq!(
            uc.unarchive_organization_projects(
                org_id,
                BulkUnarchiveMode::AllEligible,
                &[],
                Uuid::new_v4(),
                "https://iam.test",
                false,
            )
            .await
            .unwrap_err(),
            ProjectLifecycleError::Unavailable
        );
        // S-2 / RP-1: non-empty custody batches with unwired custody fail closed.
        assert_eq!(
            uc.apply_account_erasure(Uuid::new_v4(), "https://iam.test")
                .await
                .unwrap_err(),
            ProjectLifecycleError::Unavailable
        );
        // S-9: foreign issuer rejected on erasure.
        assert_eq!(
            uc.apply_account_erasure(Uuid::new_v4(), "https://foreign.test")
                .await
                .unwrap_err(),
            ProjectLifecycleError::PermissionDenied
        );
    }

    #[tokio::test]
    async fn usecase_exercises_transfer_unarchive_and_contribution_delegation() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let org_id = Uuid::new_v4();
        let pid = Uuid::new_v4();
        let uid = Uuid::new_v4();
        let nom = Uuid::new_v4();
        let tid = Uuid::new_v4();
        let uc = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "private".into())),
                purge_batches: Vec::new(),
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy.clone(),
            Some(Arc::new(StubDir {
                org_archived: false,
                admins: Vec::new(),
            })),
            Some(Arc::new(StubCustody(Arc::new(AtomicUsize::new(0))))),
        );
        assert!(matches!(
            uc.list_pending_transfers_by_initiator(uid, "https://iam.test")
                .await
                .expect("pending")
                .as_slice(),
            []
        ));
        assert!(matches!(
            uc.list_incoming_transfers_for_nominee(nom, "https://iam.test")
                .await
                .expect("incoming")
                .as_slice(),
            []
        ));
        assert!(matches!(
            uc.create_bulk_succession_transfers(
                &[],
                uid,
                "https://iam.test",
                nom,
                "https://iam.test",
                None
            )
            .await
            .unwrap_err(),
            ProjectLifecycleError::InvalidInput(_)
        ));
        let bulk = uc
            .create_bulk_succession_transfers(
                &[pid],
                uid,
                "https://iam.test",
                nom,
                "https://iam.test",
                None,
            )
            .await
            .expect("bulk");
        assert!(matches!(bulk.created_transfers.as_slice(), []));
        uc.cancel_succession_transfer(pid, tid, uid, "https://iam.test", false)
            .await
            .expect("cancel");
        assert_eq!(
            uc.accept_succession_transfer(tid, nom, "https://iam.test")
                .await
                .unwrap_err(),
            ProjectLifecycleError::Unavailable
        );
        uc.decline_succession_transfer(tid, nom, "https://iam.test")
            .await
            .expect("decline");
    }

    #[tokio::test]
    async fn usecase_exercises_unarchive_and_contribution_delegation() {
        let policy = Arc::new(PrincipalPolicy::new("https://iam.test", false).expect("policy"));
        let (org_id, pid, uid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let uc = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "private".into())),
                purge_batches: Vec::new(),
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy.clone(),
            Some(Arc::new(StubDir {
                org_archived: false,
                admins: Vec::new(),
            })),
            Some(Arc::new(StubCustody(Arc::new(AtomicUsize::new(0))))),
        );
        assert!(matches!(
            uc.archive_organization_projects(org_id, uid, "https://iam.test")
                .await
                .expect("cascade")
                .as_slice(),
            []
        ));
        assert!(matches!(
            uc.list_archived_org_projects(org_id)
                .await
                .expect("archived")
                .as_slice(),
            []
        ));
        assert_eq!(
            uc.unarchive_project(pid, uid, "https://iam.test", false)
                .await
                .expect("unarchive")
                .project_id,
            pid
        );
        let bulk_u = uc
            .unarchive_organization_projects(
                org_id,
                BulkUnarchiveMode::AllEligible,
                &[],
                uid,
                "https://iam.test",
                false,
            )
            .await
            .expect("bulk unarchive");
        assert_eq!(bulk_u.organization_id, org_id);
        assert!(matches!(
            uc.list_contributions(pid).await.expect("list").as_slice(),
            []
        ));
        let uc_arch = ProjectLifecycleUseCase::new(
            Arc::new(StubRepo {
                meta: Some(("archived".into(), Some(org_id), "private".into())),
                purge_batches: Vec::new(),
                seen_org_admins: Arc::new(std::sync::Mutex::new(Vec::new())),
            }),
            policy,
            Some(Arc::new(StubDir {
                org_archived: true,
                admins: Vec::new(),
            })),
            None,
        );
        assert_eq!(
            uc_arch
                .unarchive_organization_projects(
                    org_id,
                    BulkUnarchiveMode::AllEligible,
                    &[],
                    uid,
                    "https://iam.test",
                    false,
                )
                .await
                .unwrap_err(),
            ProjectLifecycleError::ParentOrganizationArchived
        );
    }
}
