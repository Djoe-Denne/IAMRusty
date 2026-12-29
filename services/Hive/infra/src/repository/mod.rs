//! Repository implementations using `SeaORM` for Hive domain

pub mod entity;

// Repository implementations
pub mod account_lifecycle;
pub mod external_link_cipher;
pub mod external_link_repository;
pub mod external_provider_repository;
pub mod member_role_repository;
pub mod organization_invitation_repository;
pub mod organization_member_repository;
pub mod organization_repository;
pub mod permission_repository;
pub mod resource_repository;
pub mod role_permission_repository;
pub mod sync_job_repository;
pub mod work_administration;

use rustycog::core::error::DomainError;
use sea_orm::TryIntoModel;

/// Converts a persisted `ActiveModel` into its `Model`.
///
/// # Errors
///
/// Returns [`DomainError`] if a required column is unset after persist.
pub(crate) fn model_after_persist<M: sea_orm::ModelTrait>(
    active: impl TryIntoModel<M>,
) -> Result<M, DomainError> {
    active
        .try_into_model()
        .map_err(|e| DomainError::internal_error(&format!("incomplete row after persist: {e}")))
}

// Re-export implementations for convenience
pub use external_link_repository::*;
pub use external_provider_repository::*;
pub use member_role_repository::*;
pub use organization_invitation_repository::*;
pub use organization_member_repository::*;
pub use organization_repository::*;
pub use permission_repository::*;
pub use resource_repository::*;
pub use role_permission_repository::*;
pub use sync_job_repository::*;
