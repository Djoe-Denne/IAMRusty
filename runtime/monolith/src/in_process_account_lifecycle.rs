//! Fail-closed `OnceLock<Weak<...>>` in-process bridges for account lifecycle across
//! `IAMRusty`, Hive, and Manifesto inside `oodhive-monolith` (ADR 0104 / ADR 0425).
//!
//! Storing `Weak<T>` instead of strong `Arc<T>` breaks the IAM -> Hive/Manifesto
//! reference cycle so shutdown drops every nested service's database pools cleanly.

use async_trait::async_trait;
use hive_setup::{ManifestoOrgArchiveClient, OrgLifecycleError, OrganizationLifecycleUseCase};
use iam_domain::port::account_lifecycle::{
    HiveLifecycleClient, LifecyclePeerError, ManifestoLifecycleClient, PendingTransferSummary,
    ResponsibilityCoverage, ResponsibilityItem, SuccessionCandidate, TransferScope,
};
use manifesto_setup::{ProjectLifecycleError, ProjectLifecycleUseCase};
use std::sync::{Arc, OnceLock, Weak};
use uuid::Uuid;

const fn map_hive_err(err: &OrgLifecycleError) -> LifecyclePeerError {
    match err {
        OrgLifecycleError::NotFound | OrgLifecycleError::PermissionDenied => {
            LifecyclePeerError::NotFound
        }
        OrgLifecycleError::TransferAlreadyEffective | OrgLifecycleError::Conflict(_) => {
            LifecyclePeerError::TransferAlreadyEffective
        }
        OrgLifecycleError::InvalidInput(_)
        | OrgLifecycleError::CascadeUnavailable
        | OrgLifecycleError::Unavailable => LifecyclePeerError::Unavailable,
    }
}

const fn map_manifesto_err(err: &ProjectLifecycleError) -> LifecyclePeerError {
    match err {
        ProjectLifecycleError::NotFound
        | ProjectLifecycleError::PermissionDenied
        | ProjectLifecycleError::PublicReopenRequiresStepUp => LifecyclePeerError::NotFound,
        ProjectLifecycleError::TransferAlreadyEffective
        | ProjectLifecycleError::Conflict(_)
        | ProjectLifecycleError::ParentOrganizationArchived => {
            LifecyclePeerError::TransferAlreadyEffective
        }
        ProjectLifecycleError::InvalidInput(_) | ProjectLifecycleError::Unavailable => {
            LifecyclePeerError::Unavailable
        }
    }
}

/// IAM -> Hive in-process lifecycle bridge backed by `OnceLock<Weak<OrganizationLifecycleUseCase>>`.
#[derive(Clone, Default)]
pub struct InProcessIamToHiveLifecycle {
    target: Arc<OnceLock<Weak<OrganizationLifecycleUseCase>>>,
}

impl InProcessIamToHiveLifecycle {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind the concrete Hive use case once during monolith startup.
    ///
    /// # Errors
    /// Returns an error if already bound.
    pub fn bind(&self, usecase: &Arc<OrganizationLifecycleUseCase>) -> anyhow::Result<()> {
        self.target
            .set(Arc::downgrade(usecase))
            .map_err(|_| anyhow::anyhow!("IAM -> Hive lifecycle bridge already bound"))
    }

    #[must_use]
    pub fn is_bound(&self) -> bool {
        self.target.get().and_then(Weak::upgrade).is_some()
    }

    fn upgrade(&self) -> Result<Arc<OrganizationLifecycleUseCase>, LifecyclePeerError> {
        self.target.get().and_then(Weak::upgrade).ok_or_else(|| {
            tracing::warn!(
                "IAM -> Hive monolith lifecycle bridge unavailable (unbound or dropped)"
            );
            LifecyclePeerError::Unavailable
        })
    }
}

#[async_trait]
impl HiveLifecycleClient for InProcessIamToHiveLifecycle {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        let hive = self.upgrade()?;
        let items = hive
            .assess_responsibilities(user_id, issuer)
            .await
            .map_err(|e| map_hive_err(&e))?;
        Ok(items
            .into_iter()
            .map(|item| ResponsibilityItem {
                scope: TransferScope::Organization,
                resource_id: item.organization_id,
                resource_name: item.organization_name,
                organization_id: Some(item.organization_id),
                archived: item.archived,
                blocking: item.blocking,
                required_responsibility: item.required_responsibility,
                coverage: ResponsibilityCoverage {
                    covered_by_other_admin: item.covered_by_other_admin,
                    covered_by_org_inheritance: false,
                    requires_direct_project_transfer: false,
                },
                allowed_actions: item.allowed_actions,
                eligible_successors: item
                    .eligible_successors
                    .into_iter()
                    .map(|c| SuccessionCandidate {
                        user_id: c.user_id,
                        issuer: c.issuer,
                        display_label: c.display_label,
                        is_organization_admin: c.is_organization_admin,
                    })
                    .collect(),
                pending_transfer: item.pending_transfer.map(|t| PendingTransferSummary {
                    transfer_id: t.transfer_id,
                    scope: TransferScope::Organization,
                    resource_id: t.organization_id,
                    resource_name: t.organization_name,
                    nominee_user_id: t.nominee_user_id,
                    nominee_issuer: t.nominee_issuer,
                    status: t.status,
                    expires_at: t.expires_at,
                }),
            })
            .collect())
    }

    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        let hive = self.upgrade()?;
        let transfers = hive
            .list_pending_transfers_by_initiator(user_id, issuer)
            .await
            .map_err(|e| map_hive_err(&e))?;
        Ok(transfers
            .into_iter()
            .map(|t| PendingTransferSummary {
                scope: TransferScope::Organization,
                transfer_id: t.transfer_id,
                resource_id: t.organization_id,
                resource_name: t.organization_name,
                nominee_user_id: t.nominee_user_id,
                nominee_issuer: t.nominee_issuer,
                status: t.status,
                expires_at: t.expires_at,
            })
            .collect())
    }

    async fn cancel_pending_transfer(
        &self,
        user_id: Uuid,
        issuer: &str,
        organization_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        let hive = self.upgrade()?;
        hive.cancel_succession_transfer(organization_id, transfer_id, user_id, issuer, true)
            .await
            .map_err(|e| map_hive_err(&e))
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        let hive = self.upgrade()?;
        hive.apply_account_erasure(user_id, issuer)
            .await
            .map_err(|e| map_hive_err(&e))
    }
}

/// IAM -> Manifesto in-process lifecycle bridge backed by `OnceLock<Weak<ProjectLifecycleUseCase>>`.
#[derive(Clone, Default)]
pub struct InProcessIamToManifestoLifecycle {
    target: Arc<OnceLock<Weak<ProjectLifecycleUseCase>>>,
}

impl InProcessIamToManifestoLifecycle {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind the concrete Manifesto use case once during monolith startup.
    ///
    /// # Errors
    /// Returns an error if already bound.
    pub fn bind(&self, usecase: &Arc<ProjectLifecycleUseCase>) -> anyhow::Result<()> {
        self.target
            .set(Arc::downgrade(usecase))
            .map_err(|_| anyhow::anyhow!("IAM -> Manifesto lifecycle bridge already bound"))
    }

    #[must_use]
    pub fn is_bound(&self) -> bool {
        self.target.get().and_then(Weak::upgrade).is_some()
    }

    fn upgrade(&self) -> Result<Arc<ProjectLifecycleUseCase>, LifecyclePeerError> {
        self.target.get().and_then(Weak::upgrade).ok_or_else(|| {
            tracing::warn!(
                "IAM -> Manifesto monolith lifecycle bridge unavailable (unbound or dropped)"
            );
            LifecyclePeerError::Unavailable
        })
    }
}

#[async_trait]
impl ManifestoLifecycleClient for InProcessIamToManifestoLifecycle {
    async fn assess_responsibilities(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<ResponsibilityItem>, LifecyclePeerError> {
        let manifesto = self.upgrade()?;
        let items = manifesto
            .assess_responsibilities(user_id, issuer)
            .await
            .map_err(|e| map_manifesto_err(&e))?;
        Ok(items
            .into_iter()
            .map(|item| ResponsibilityItem {
                scope: TransferScope::Project,
                resource_id: item.project_id,
                resource_name: item.project_name,
                organization_id: item.organization_id,
                archived: item.status == "archived",
                blocking: item.blocking,
                required_responsibility: item.required_responsibility,
                coverage: ResponsibilityCoverage {
                    covered_by_other_admin: false,
                    covered_by_org_inheritance: item.covered_by_org_inheritance,
                    requires_direct_project_transfer: item.requires_direct_project_transfer,
                },
                allowed_actions: item.allowed_actions,
                eligible_successors: item
                    .eligible_successors
                    .into_iter()
                    .map(|c| SuccessionCandidate {
                        user_id: c.user_id,
                        issuer: c.issuer,
                        display_label: c.display_label,
                        is_organization_admin: c.is_organization_admin,
                    })
                    .collect(),
                pending_transfer: item.pending_transfer.map(|t| PendingTransferSummary {
                    transfer_id: t.transfer_id,
                    scope: TransferScope::Project,
                    resource_id: t.project_id,
                    resource_name: t.project_name,
                    nominee_user_id: t.nominee_user_id,
                    nominee_issuer: t.nominee_issuer,
                    status: t.status,
                    expires_at: t.expires_at,
                }),
            })
            .collect())
    }

    async fn list_pending_transfers(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<Vec<PendingTransferSummary>, LifecyclePeerError> {
        let manifesto = self.upgrade()?;
        let transfers = manifesto
            .list_pending_transfers_by_initiator(user_id, issuer)
            .await
            .map_err(|e| map_manifesto_err(&e))?;
        Ok(transfers
            .into_iter()
            .map(|t| PendingTransferSummary {
                scope: TransferScope::Project,
                transfer_id: t.transfer_id,
                resource_id: t.project_id,
                resource_name: t.project_name,
                nominee_user_id: t.nominee_user_id,
                nominee_issuer: t.nominee_issuer,
                status: t.status,
                expires_at: t.expires_at,
            })
            .collect())
    }

    async fn cancel_pending_transfer(
        &self,
        user_id: Uuid,
        issuer: &str,
        project_id: Uuid,
        transfer_id: Uuid,
    ) -> Result<(), LifecyclePeerError> {
        let manifesto = self.upgrade()?;
        manifesto
            .cancel_succession_transfer(project_id, transfer_id, user_id, issuer, true)
            .await
            .map_err(|e| map_manifesto_err(&e))
    }

    async fn apply_account_erasure(
        &self,
        user_id: Uuid,
        issuer: &str,
    ) -> Result<(), LifecyclePeerError> {
        let manifesto = self.upgrade()?;
        manifesto
            .apply_account_erasure(user_id, issuer)
            .await
            .map_err(|e| map_manifesto_err(&e))
    }
}

/// Hive -> Manifesto organization archive cascade bridge backed by `OnceLock<Weak<ProjectLifecycleUseCase>>`.
#[derive(Clone, Default)]
pub struct InProcessHiveToManifestoArchive {
    target: Arc<OnceLock<Weak<ProjectLifecycleUseCase>>>,
}

impl InProcessHiveToManifestoArchive {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind the concrete Manifesto use case once during monolith startup.
    ///
    /// # Errors
    /// Returns an error if already bound.
    pub fn bind(&self, usecase: &Arc<ProjectLifecycleUseCase>) -> anyhow::Result<()> {
        self.target
            .set(Arc::downgrade(usecase))
            .map_err(|_| anyhow::anyhow!("Hive -> Manifesto archive bridge already bound"))
    }

    #[must_use]
    pub fn is_bound(&self) -> bool {
        self.target.get().and_then(Weak::upgrade).is_some()
    }
}

#[async_trait]
impl ManifestoOrgArchiveClient for InProcessHiveToManifestoArchive {
    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, OrgLifecycleError> {
        let manifesto = self.target.get().and_then(Weak::upgrade).ok_or_else(|| {
            tracing::warn!(
                "Hive -> Manifesto monolith archive bridge unavailable (unbound or dropped)"
            );
            OrgLifecycleError::CascadeUnavailable
        })?;
        manifesto
            .archive_organization_projects(organization_id, actor_user_id, actor_issuer)
            .await
            .map_err(|err| {
                tracing::warn!(
                    organization_id = %organization_id,
                    error = %err,
                    "Hive -> Manifesto monolith archive cascade failed"
                );
                OrgLifecycleError::CascadeUnavailable
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InProcessHiveToManifestoArchive, InProcessIamToHiveLifecycle,
        InProcessIamToManifestoLifecycle,
    };
    use hive_setup::{ManifestoOrgArchiveClient, OrgLifecycleError};
    use iam_domain::port::account_lifecycle::{
        HiveLifecycleClient, LifecyclePeerError, ManifestoLifecycleClient,
    };
    use uuid::Uuid;

    #[tokio::test]
    async fn unbound_bridges_fail_closed() {
        let iam_hive = InProcessIamToHiveLifecycle::new();
        let iam_manifesto = InProcessIamToManifestoLifecycle::new();
        let hive_manifesto = InProcessHiveToManifestoArchive::new();
        assert!(!iam_hive.is_bound());
        assert!(!iam_manifesto.is_bound());
        assert!(!hive_manifesto.is_bound());
        assert_eq!(
            iam_hive
                .assess_responsibilities(Uuid::new_v4(), "https://iam.test")
                .await
                .unwrap_err(),
            LifecyclePeerError::Unavailable
        );
        assert_eq!(
            iam_manifesto
                .assess_responsibilities(Uuid::new_v4(), "https://iam.test")
                .await
                .unwrap_err(),
            LifecyclePeerError::Unavailable
        );
        assert_eq!(
            hive_manifesto
                .archive_organization_projects(Uuid::new_v4(), Uuid::new_v4(), "https://iam.test")
                .await
                .unwrap_err(),
            OrgLifecycleError::CascadeUnavailable
        );
    }
}
