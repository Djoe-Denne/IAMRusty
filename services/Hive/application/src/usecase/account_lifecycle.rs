//! Application use case for Hive organization archival, responsibilities, and 14-day succession transfers (ADR 0425).

use hive_domain::port::account_lifecycle::{
    CreateOrgSuccessionTransferInput, ManifestoOrgArchiveClient, OrgArchiveOutcome,
    OrgLifecycleError, OrgPendingTransfer, OrgResponsibilityItem, OrgSuccessionCandidate,
    OrgUnarchiveOutcome, OrganizationLifecycleRepository,
};
use std::sync::Arc;
use uuid::Uuid;

/// Coordinates organization responsibility assessment, archival cascade to Manifesto,
/// explicit unarchival (without auto-reopening projects), and 14-day PII-free succession transfers.
pub struct OrganizationLifecycleUseCase {
    repo: Arc<dyn OrganizationLifecycleRepository>,
    manifesto_archive: Arc<dyn ManifestoOrgArchiveClient>,
}

impl OrganizationLifecycleUseCase {
    #[must_use]
    pub const fn new(
        repo: Arc<dyn OrganizationLifecycleRepository>,
        manifesto_archive: Arc<dyn ManifestoOrgArchiveClient>,
    ) -> Self {
        Self {
            repo,
            manifesto_archive,
        }
    }

    /// Assess all organization responsibilities for `user_id`/`issuer`.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if storage is unavailable.
    pub async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgResponsibilityItem>, OrgLifecycleError> {
        self.repo.assess_responsibilities(user_id, issuer).await
    }

    /// List pending organization succession transfers initiated by `user_id`/`issuer`.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if storage is unavailable.
    pub async fn list_pending_transfers_by_initiator(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
        self.repo
            .list_pending_transfers_by_initiator(user_id, issuer)
            .await
    }

    /// List incoming pending organization succession transfers awaiting acceptance by `nominee`.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if storage is unavailable.
    pub async fn list_incoming_transfers_for_nominee(
        &self,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<Vec<OrgPendingTransfer>, OrgLifecycleError> {
        self.repo
            .list_incoming_transfers_for_nominee(nominee_user_id, nominee_issuer)
            .await
    }

    /// Archive an organization and synchronously cascade `organization_archive` disablement
    /// to Manifesto. Fails closed (`CascadeUnavailable`) if Manifesto cannot confirm cascade.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError::NotFound`] if the organization does not exist,
    /// [`OrgLifecycleError::CascadeUnavailable`] if Manifesto cascade fails, or storage errors.
    pub async fn archive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<OrgArchiveOutcome, OrgLifecycleError> {
        if !self.repo.organization_exists(organization_id).await? {
            return Err(OrgLifecycleError::NotFound);
        }
        let disabled_project_ids = self
            .manifesto_archive
            .archive_organization_projects(organization_id, actor_user_id, actor_issuer)
            .await?;
        let archived_at = self
            .repo
            .archive_organization(organization_id, actor_user_id, actor_issuer)
            .await?;
        Ok(OrgArchiveOutcome {
            organization_id,
            archived_at,
            disabled_project_ids,
        })
    }

    /// Explicitly unarchive an organization. Projects remain archived until explicitly reopened (`STORY-018`).
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if the organization does not exist or storage fails.
    pub async fn unarchive_organization(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<OrgUnarchiveOutcome, OrgLifecycleError> {
        self.repo
            .unarchive_organization(organization_id, actor_user_id, actor_issuer)
            .await?;
        Ok(OrgUnarchiveOutcome {
            organization_id,
            archived: false,
            projects_reopened_automatically: false,
        })
    }

    /// Create a 14-day organization succession transfer invitation.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] on invalid nominee, permission denial, conflict, or storage error.
    pub async fn create_succession_transfer(
        &self,
        input: CreateOrgSuccessionTransferInput,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
        self.repo.create_succession_transfer(input).await
    }

    /// Cancel a pending organization succession transfer without unarchiving the organization.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError::TransferAlreadyEffective`] if already accepted.
    pub async fn cancel_succession_transfer(
        &self,
        organization_id: Uuid,
        transfer_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
        allow_hidden_initiator: bool,
    ) -> Result<(), OrgLifecycleError> {
        self.repo
            .cancel_succession_transfer(
                organization_id,
                transfer_id,
                actor_user_id,
                actor_issuer,
                allow_hidden_initiator,
            )
            .await
    }

    /// Accept an incoming pending organization succession transfer as the designated nominee.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if transfer is missing, expired, already resolved, or storage fails.
    pub async fn accept_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<OrgPendingTransfer, OrgLifecycleError> {
        self.repo
            .accept_succession_transfer(transfer_id, nominee_user_id, nominee_issuer)
            .await
    }

    /// Decline an incoming pending organization succession transfer as the designated nominee.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if transfer is missing or no longer pending.
    pub async fn decline_succession_transfer(
        &self,
        transfer_id: Uuid,
        nominee_user_id: Uuid,
        nominee_issuer: &str,
    ) -> Result<(), OrgLifecycleError> {
        self.repo
            .decline_succession_transfer(transfer_id, nominee_user_id, nominee_issuer)
            .await
    }

    /// Idempotently apply definitive account erasure across Hive organizations and transfers.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if storage is unavailable.
    pub async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), OrgLifecycleError> {
        self.repo.apply_account_erasure(user_id, issuer).await
    }

    /// Return whether an organization is currently archived (used by Manifesto unarchive checks).
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if not found or storage fails.
    pub async fn is_organization_archived(
        &self,
        organization_id: Uuid,
    ) -> Result<bool, OrgLifecycleError> {
        self.repo.is_organization_archived(organization_id).await
    }

    /// List active admins/owner of an organization for Manifesto project succession suggestions.
    ///
    /// # Errors
    /// Returns [`OrgLifecycleError`] if storage fails.
    pub async fn list_active_admins(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError> {
        self.repo.list_active_admins(organization_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::OrganizationLifecycleUseCase;
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use hive_domain::port::account_lifecycle::{
        CreateOrgSuccessionTransferInput, ManifestoOrgArchiveClient, OrgLifecycleError,
        OrgPendingTransfer, OrgResponsibilityItem, OrgSuccessionCandidate,
        OrganizationLifecycleRepository,
    };
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use uuid::Uuid;

    struct StubRepo {
        exists: bool,
        archived_called: Arc<AtomicBool>,
    }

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
            Ok(self.exists)
        }
        async fn archive_organization(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<DateTime<Utc>, OrgLifecycleError> {
            self.archived_called.store(true, Ordering::SeqCst);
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
            Err(OrgLifecycleError::Unavailable)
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
            Err(OrgLifecycleError::Unavailable)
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
            Ok(false)
        }
        async fn list_active_admins(
            &self,
            _: Uuid,
        ) -> Result<Vec<OrgSuccessionCandidate>, OrgLifecycleError> {
            Ok(Vec::new())
        }
    }

    struct StubCascade(Result<Vec<Uuid>, OrgLifecycleError>);

    #[async_trait]
    impl ManifestoOrgArchiveClient for StubCascade {
        async fn archive_organization_projects(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Vec<Uuid>, OrgLifecycleError> {
            self.0.clone()
        }
    }

    #[tokio::test]
    async fn archive_fails_closed_when_manifesto_cascade_is_unavailable() {
        let archived_called = Arc::new(AtomicBool::new(false));
        let uc = OrganizationLifecycleUseCase::new(
            Arc::new(StubRepo {
                exists: true,
                archived_called: archived_called.clone(),
            }),
            Arc::new(StubCascade(Err(OrgLifecycleError::CascadeUnavailable))),
        );
        let err = uc
            .archive_organization(Uuid::new_v4(), Uuid::new_v4(), "https://iam.test")
            .await
            .expect_err("must fail closed");
        assert_eq!(err, OrgLifecycleError::CascadeUnavailable);
        assert!(
            !archived_called.load(Ordering::SeqCst),
            "Hive must not mark org archived when Manifesto cascade fails"
        );
    }

    #[tokio::test]
    async fn archive_returns_disabled_projects_and_unarchive_never_reopens_projects() {
        let archived_called = Arc::new(AtomicBool::new(false));
        let disabled_project = Uuid::new_v4();
        let org_id = Uuid::new_v4();
        let uc = OrganizationLifecycleUseCase::new(
            Arc::new(StubRepo {
                exists: true,
                archived_called: archived_called.clone(),
            }),
            Arc::new(StubCascade(Ok(vec![disabled_project]))),
        );
        let outcome = uc
            .archive_organization(org_id, Uuid::new_v4(), "https://iam.test")
            .await
            .expect("archive succeeds");
        assert!(archived_called.load(Ordering::SeqCst));
        assert_eq!(outcome.disabled_project_ids, vec![disabled_project]);

        let unarchived = uc
            .unarchive_organization(org_id, Uuid::new_v4(), "https://iam.test")
            .await
            .expect("unarchive succeeds");
        assert!(!unarchived.archived);
        assert!(!unarchived.projects_reopened_automatically);
    }

    #[tokio::test]
    async fn usecase_forwards_lifecycle_reads_transfers_and_missing_org_errors() {
        let missing_uc = OrganizationLifecycleUseCase::new(
            Arc::new(StubRepo {
                exists: false,
                archived_called: Arc::new(AtomicBool::new(false)),
            }),
            Arc::new(StubCascade(Ok(Vec::new()))),
        );
        let org_id = Uuid::new_v4();
        let uid = Uuid::new_v4();
        let tid = Uuid::new_v4();
        assert_eq!(
            missing_uc
                .archive_organization(org_id, uid, "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::NotFound
        );
        assert!(matches!(
            missing_uc
                .assess_responsibilities(uid, "https://iam.test")
                .await
                .expect("assess")
                .as_slice(),
            []
        ));
        assert!(matches!(
            missing_uc
                .list_pending_transfers_by_initiator(uid, "https://iam.test")
                .await
                .expect("pending")
                .as_slice(),
            []
        ));
        assert!(matches!(
            missing_uc
                .list_incoming_transfers_for_nominee(uid, "https://iam.test")
                .await
                .expect("incoming")
                .as_slice(),
            []
        ));
        missing_uc
            .cancel_succession_transfer(org_id, tid, uid, "https://iam.test", true)
            .await
            .expect("cancel");
        missing_uc
            .decline_succession_transfer(tid, uid, "https://iam.test")
            .await
            .expect("decline");
        missing_uc
            .apply_account_erasure(uid, "https://iam.test")
            .await
            .expect("erasure");
        assert!(!missing_uc
            .is_organization_archived(org_id)
            .await
            .expect("archived"));
        assert!(matches!(
            missing_uc
                .list_active_admins(org_id)
                .await
                .expect("admins")
                .as_slice(),
            []
        ));
        assert_eq!(
            missing_uc
                .accept_succession_transfer(tid, uid, "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::Unavailable
        );
    }
}
