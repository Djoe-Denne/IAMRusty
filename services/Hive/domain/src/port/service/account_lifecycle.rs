//! Outbound service port for Hive -> Manifesto organization archive cascade (ADR 0104 / 0425).

use async_trait::async_trait;
use uuid::Uuid;

use crate::port::repository::account_lifecycle::OrgLifecycleError;

/// Outbound port (ADR 0104) called by Hive when archiving an organization to synchronously
/// disable its non-archived projects in Manifesto (`archive_reason = organization_archive`).
#[async_trait]
pub trait ManifestoOrgArchiveClient: Send + Sync {
    /// Synchronously archive all non-archived projects belonging to `organization_id`
    /// with `archive_reason = organization_archive` and clear their pending plan relays.
    async fn archive_organization_projects(
        &self,
        organization_id: Uuid,
        actor_user_id: Uuid,
        actor_issuer: &str,
    ) -> Result<Vec<Uuid>, OrgLifecycleError>;
}
