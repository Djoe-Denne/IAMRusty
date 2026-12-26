use async_trait::async_trait;
use rustycog::core::error::DomainError;
use rustycog::permission::PrincipalRef;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Total budget for one private custody call in either deployment mode.
pub const PROJECT_CUSTODY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Taken from the authorized project, never a caller-provided decryption scope.
#[derive(Clone, Copy, Serialize)]
pub struct ProjectScope<'a> {
    pub organization: Uuid,
    pub project: Uuid,
    pub revision: i64,
    pub actor: &'a PrincipalRef,
}

/// Admitted project data only. Project publication and backup manifests
/// cannot be addressed through the material operations.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialPurpose {
    Message,
    Draft,
    AttachmentChunk,
    AttachmentManifest,
    SearchIndex,
    Embedding,
    Prompt,
    Generated,
}

#[derive(Serialize)]
pub struct MaterialPart<'a> {
    pub record: Uuid,
    pub purpose: MaterialPurpose,
    pub payload: &'a str,
}

/// Workload-only protection service. The owning service authorizes each operation.
#[async_trait]
pub trait ProjectCustody: Send + Sync {
    async fn prepare(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        payload: &str,
    ) -> Result<(), DomainError>;
    async fn settle(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        committed: bool,
    ) -> Result<(), DomainError>;
    async fn recover(&self, scope: ProjectScope<'_>, record: Uuid) -> Result<String, DomainError>;
    async fn append(
        &self,
        scope: ProjectScope<'_>,
        parts: &[MaterialPart<'_>],
    ) -> Result<(), DomainError>;
    async fn read_part(
        &self,
        scope: ProjectScope<'_>,
        record: Uuid,
        purpose: MaterialPurpose,
    ) -> Result<String, DomainError>;
}

/// Fresh Hive decision for an authenticated action. Independent grants still
/// require the existing project and `OpenFGA` checks.
#[derive(Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryVerdict {
    Denied,
    Independent,
    Mapped,
}

/// Hive's scoped decision. Only the exact resource owner supplies the organization.
#[async_trait]
pub trait OrganizationDirectory: Send + Sync {
    /// `None` withdraws this owner entirely. `Some` adds exact, non-suspended
    /// project reads to independent grants. The result belongs to one request.
    async fn project_reads(
        &self,
        organization: uuid::Uuid,
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<Option<std::collections::BTreeSet<uuid::Uuid>>, DomainError>;

    /// Batched variant of [`Self::project_reads`] resolving up to one owner batch
    /// in a single round trip. Omitted organizations are withdrawn or unavailable.
    async fn project_reads_batch(
        &self,
        organizations: &[uuid::Uuid],
        actor: &rustycog::permission::PrincipalRef,
    ) -> Result<
        std::collections::BTreeMap<uuid::Uuid, std::collections::BTreeSet<uuid::Uuid>>,
        DomainError,
    > {
        let mut scope = std::collections::BTreeMap::new();
        for &organization in organizations {
            if let Ok(Some(projects)) = self.project_reads(organization, actor).await {
                scope.insert(organization, projects);
            }
        }
        Ok(scope)
    }

    async fn decision(
        &self,
        organization: uuid::Uuid,
        actor: &rustycog::permission::PrincipalRef,
        project: Option<uuid::Uuid>,
        action: rustycog::permission::Permission,
    ) -> Result<DirectoryVerdict, DomainError>;
}

/// Component information from the component register service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentInfo {
    pub component_type: String,
    pub name: String,
    pub description: Option<String>,
    pub version: String,
    pub endpoint: String,
    /// Pin descripteur 0002 (`sha256:` + 64 hex). Absent pour les types non Apparatus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Capacités `requires` du manifeste de type. Absent = non fourni par le catalogue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_capabilities: Option<Vec<String>>,
}

/// Port for interacting with the component service/register
#[async_trait]
pub trait ComponentServicePort: Send + Sync {
    /// List all available component types
    async fn list_available_components(&self) -> Result<Vec<ComponentInfo>, DomainError>;

    /// Check if a component type exists
    async fn component_exists(&self, component_type: &str) -> Result<bool, DomainError> {
        let components = self.list_available_components().await?;
        Ok(components
            .iter()
            .any(|c| c.component_type == component_type))
    }

    /// Lookup one catalog row by type (`digest` / `declared_capabilities` for attach).
    async fn find_component(
        &self,
        component_type: &str,
    ) -> Result<Option<ComponentInfo>, DomainError> {
        let components = self.list_available_components().await?;
        Ok(components
            .into_iter()
            .find(|c| c.component_type == component_type))
    }
}
