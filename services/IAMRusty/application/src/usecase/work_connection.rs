//! IAM administration consumes a current Hive decision, never an identity
//! inferred from tracing metadata. The repository owns the final locked checks.

mod catalogue;

use std::sync::Arc;

use async_trait::async_trait;
use iam_domain::{
    entity::work_connection::{
        validate_label, Administration, ApprovedSlot, Audit, Operation, Receipt, Refusal,
    },
    port::repository::work_connection::{Mutation, WorkConnectionRepository, WriteError},
};
use uuid::Uuid;

pub use catalogue::WorkConnectionCatalogue;

/// Opaque server-side selection, checked against the immutable boot catalogue.
#[derive(Clone, Copy)]
pub struct WorkConnectionTarget {
    pub organization_id: Uuid,
    pub registration_id: Uuid,
    pub connection_id: Uuid,
}

#[async_trait]
pub trait WorkConnectionUseCase: Send + Sync {
    async fn apply(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Audit, WriteError>;

    async fn receipt(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation_id: Uuid,
    ) -> Result<Option<Audit>, WriteError>;
}

pub struct WorkConnectionUseCaseImpl {
    catalogue: WorkConnectionCatalogue,
    writer: Arc<dyn WorkConnectionRepository>,
}

impl WorkConnectionUseCaseImpl {
    #[must_use]
    pub const fn new(
        catalogue: WorkConnectionCatalogue,
        writer: Arc<dyn WorkConnectionRepository>,
    ) -> Self {
        Self { catalogue, writer }
    }

    fn select(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
    ) -> Result<ApprovedSlot<'_>, Refusal> {
        if !matches!(authorization, Administration::Current { organization_id, .. }
            if organization_id == target.organization_id)
        {
            return Err(Refusal::Unauthorized);
        }
        let slot = self.catalogue.resolve(target)?;
        authorization.actor(slot.registration)?;
        Ok(slot)
    }
}

fn validate_mutation(operation: Operation, mutation: Mutation<'_>) -> Result<(), Refusal> {
    if operation.id.is_nil() || operation.correlation_id.is_nil() {
        return Err(Refusal::OperationConflict);
    }
    if matches!(mutation, Mutation::Create { .. }) != operation.expected_version.is_none()
        || operation.expected_version == Some(0)
    {
        return Err(Refusal::StaleVersion);
    }
    match mutation {
        Mutation::Create { label } => validate_label(label),
        Mutation::Draft {
            label,
            configuration_version,
        } => {
            validate_label(label)?;
            // A valid version can have been retired since the original commit.
            // The locked writer compares the exact receipt before checking
            // current material eligibility for a new revision.
            if configuration_version == 0 || i64::try_from(configuration_version).is_err() {
                return Err(Refusal::InvalidConfiguration);
            }
            Ok(())
        }
        Mutation::Test { revision: 0 }
        | Mutation::Enable { revision: 0 }
        | Mutation::Rollback { revision: 0 } => Err(Refusal::WrongRevision),
        Mutation::Finish { test_id } if test_id.is_nil() => Err(Refusal::InvalidTest),
        _ => Ok(()),
    }
}

// Expose the redacted fact only. A recovered receipt is not a live policy.
fn checked_audit(
    slot: ApprovedSlot<'_>,
    authorization: Administration<'_>,
    operation_id: Uuid,
    receipt: &Receipt,
) -> Result<Audit, WriteError> {
    let registration = slot.registration;
    let audit = receipt.audit;
    if audit.organization_id != registration.organization_id
        || audit.connection_id != registration.connection_id
        || audit.authority_id != registration.authority_id
        || audit.actor != authorization.actor(registration)?
        || audit.operation_id != operation_id
    {
        return Err(WriteError::Unavailable);
    }
    Ok(audit)
}

#[async_trait]
impl WorkConnectionUseCase for WorkConnectionUseCaseImpl {
    async fn apply(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Audit, WriteError> {
        let slot = self.select(authorization, target)?;
        validate_mutation(operation, mutation)?;
        let receipt = self
            .writer
            .apply(slot, authorization, operation, mutation)
            .await?;
        checked_audit(slot, authorization, operation.id, &receipt)
    }

    async fn receipt(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation_id: Uuid,
    ) -> Result<Option<Audit>, WriteError> {
        let slot = self.select(authorization, target)?;
        if operation_id.is_nil() {
            return Err(Refusal::OperationConflict.into());
        }
        self.writer
            .receipt(slot.registration, authorization, operation_id)
            .await?
            .as_ref()
            .map(|receipt| checked_audit(slot, authorization, operation_id, receipt))
            .transpose()
    }
}
