//! IAM administration consumes a current Hive decision, never an identity
//! inferred from tracing metadata. The repository owns the final locked checks.

mod catalogue;
mod views;

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use async_trait::async_trait;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use iam_domain::{
    entity::work_connection::{
        validate_label, view::ConnectionDetail, Administration, ApprovedSlot, Operation, Receipt,
        Refusal,
    },
    port::repository::work_connection::{Mutation, WorkConnectionRepository, WriteError},
};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use catalogue::WorkConnectionCatalogue;
pub use iam_domain::port::repository::work_connection::VisibleWorkConnection;
pub use views::{Committed, RegistrationChoice, WorkConnectionFact, WorkConnectionList};

/// Creation selects an operator registration. Later operations name only
/// the durable connection. IAM resolves the other coordinate.
#[derive(Clone, Copy)]
pub enum WorkConnectionTarget {
    Registration(Uuid),
    Connection(Uuid),
}

/// A work sign-in selector is separate from a provider connection.
#[derive(Clone, Copy)]
pub enum EntryReferenceChange {
    Issue { expires_at: i64 },
    Revoke,
}

/// The plaintext is returned only to the issuing call. It must not be logged.
#[must_use]
pub enum EntryReferenceResult {
    Issued(String),
    AlreadyIssued,
    Revoked,
}

#[async_trait]
pub trait WorkConnectionUseCase: Send + Sync {
    async fn manage_entry_reference(
        &self,
        authorization: Administration<'_>,
        reference: Uuid,
        change: EntryReferenceChange,
    ) -> Result<EntryReferenceResult, WriteError>;

    async fn organization_for_entry_reference(
        &self,
        entry: &str,
    ) -> Result<Option<Uuid>, WriteError>;

    async fn discover_entry_connections(
        &self,
        entry: &str,
    ) -> Result<Vec<VisibleWorkConnection>, WriteError>;

    async fn list(
        &self,
        authorization: Administration<'_>,
    ) -> Result<WorkConnectionList, WriteError>;

    async fn get(
        &self,
        authorization: Administration<'_>,
        connection_id: Uuid,
    ) -> Result<ConnectionDetail, WriteError>;

    async fn apply(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Committed, WriteError>;

    async fn receipt(
        &self,
        authorization: Administration<'_>,
        operation_id: Uuid,
    ) -> Result<Committed, WriteError>;
}

pub struct WorkConnectionUseCaseImpl {
    catalogue: Arc<WorkConnectionCatalogue>,
    writer: Arc<dyn WorkConnectionRepository>,
}

pub(crate) fn entry_digest(entry: &str) -> Option<[u8; 32]> {
    if entry.len() != 43
        || !URL_SAFE_NO_PAD
            .decode(entry)
            .is_ok_and(|bytes| bytes.len() == 32)
    {
        return None;
    }
    Some(Sha256::digest(entry.as_bytes()).into())
}

impl WorkConnectionUseCaseImpl {
    #[must_use]
    pub const fn new(
        catalogue: Arc<WorkConnectionCatalogue>,
        writer: Arc<dyn WorkConnectionRepository>,
    ) -> Self {
        Self { catalogue, writer }
    }

    fn select(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
    ) -> Result<ApprovedSlot<'_>, Refusal> {
        self.catalogue
            .resolve(authorization.organization_id()?, target)
    }
}

fn validate_mutation(operation: Operation, mutation: Mutation<'_>) -> Result<(), Refusal> {
    if operation.id.is_nil() || operation.correlation_id.is_nil() {
        return Err(Refusal::OperationConflict);
    }
    if matches!(mutation, Mutation::Create { .. }) != operation.expected_version.is_none()
        || operation
            .expected_version
            .is_some_and(|v| v == 0 || i64::try_from(v).is_err())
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
        Mutation::Test { revision }
        | Mutation::Enable { revision }
        | Mutation::Rollback { revision }
            if revision == 0 || i64::try_from(revision).is_err() =>
        {
            Err(Refusal::WrongRevision)
        }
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
) -> Result<Committed, WriteError> {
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
    Ok(audit.into())
}

#[async_trait]
impl WorkConnectionUseCase for WorkConnectionUseCaseImpl {
    async fn manage_entry_reference(
        &self,
        authorization: Administration<'_>,
        reference: Uuid,
        change: EntryReferenceChange,
    ) -> Result<EntryReferenceResult, WriteError> {
        let organization = authorization.organization_id()?;
        match change {
            EntryReferenceChange::Issue { expires_at } => {
                let mut random = [0_u8; 32];
                OsRng
                    .try_fill_bytes(&mut random)
                    .map_err(|_| WriteError::Unavailable)?;
                let entry = URL_SAFE_NO_PAD.encode(random);
                let digest = Sha256::digest(entry.as_bytes()).into();
                let created = self
                    .writer
                    .issue_entry_reference(
                        authorization,
                        organization,
                        reference,
                        digest,
                        expires_at,
                    )
                    .await?;
                Ok(if created {
                    EntryReferenceResult::Issued(entry)
                } else {
                    EntryReferenceResult::AlreadyIssued
                })
            }
            EntryReferenceChange::Revoke => {
                self.writer
                    .revoke_entry_reference(authorization, organization, reference)
                    .await?;
                Ok(EntryReferenceResult::Revoked)
            }
        }
    }

    async fn organization_for_entry_reference(
        &self,
        entry: &str,
    ) -> Result<Option<Uuid>, WriteError> {
        let Some(digest) = entry_digest(entry) else {
            return Ok(None);
        };
        self.writer.organization_for_entry_reference(digest).await
    }

    async fn discover_entry_connections(
        &self,
        entry: &str,
    ) -> Result<Vec<VisibleWorkConnection>, WriteError> {
        let Some(digest) = entry_digest(entry) else {
            return Ok(Vec::new());
        };
        let Some(organization) = self.writer.organization_for_entry_reference(digest).await? else {
            return Ok(Vec::new());
        };
        let slots = self.catalogue.browser_choices(organization);
        let mut choices = self
            .writer
            .visible_entry_connections(organization, digest, &slots)
            .await?;
        for choice in &mut choices {
            choice.signup_available = self
                .catalogue
                .signup_available(organization, choice.connection_id);
        }
        Ok(choices)
    }

    async fn list(
        &self,
        authorization: Administration<'_>,
    ) -> Result<WorkConnectionList, WriteError> {
        let organization = authorization.organization_id()?;
        let empty = BTreeMap::new();
        let approved = self.catalogue.approved(organization).unwrap_or(&empty);
        let mut connections = self.writer.list(authorization, approved).await?;
        let mut claimed = HashSet::new();
        for connection in &connections {
            let registration = approved.get(&connection.connection_id);
            if registration.map(|r| r.registration_id) != Some(connection.registration_id)
                || !claimed.insert(connection.connection_id)
            {
                return Err(WriteError::Unavailable);
            }
        }
        connections.sort_unstable_by_key(|c| c.connection_id);
        Ok(WorkConnectionList {
            registrations: self.catalogue.choices(approved, &claimed),
            connections,
        })
    }

    async fn get(
        &self,
        authorization: Administration<'_>,
        connection_id: Uuid,
    ) -> Result<ConnectionDetail, WriteError> {
        let slot = self.select(
            authorization,
            WorkConnectionTarget::Connection(connection_id),
        )?;
        let mut detail = self
            .writer
            .get(authorization, slot.registration)
            .await?
            .ok_or(Refusal::WrongRegistration)?;
        if detail.connection.connection_id != connection_id
            || detail.connection.registration_id != slot.registration.registration_id
        {
            return Err(WriteError::Unavailable);
        }
        detail.configuration_versions = slot.versions.keys().copied().collect();
        Ok(detail)
    }

    async fn apply(
        &self,
        authorization: Administration<'_>,
        target: WorkConnectionTarget,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Committed, WriteError> {
        let slot = self.select(authorization, target)?;
        if matches!(mutation, Mutation::Create { .. })
            != matches!(target, WorkConnectionTarget::Registration(_))
        {
            return Err(Refusal::InvalidConfiguration.into());
        }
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
        operation_id: Uuid,
    ) -> Result<Committed, WriteError> {
        let organization = authorization.organization_id()?;
        if operation_id.is_nil() {
            return Err(Refusal::OperationConflict.into());
        }
        if self.catalogue.approved(organization).is_none() {
            return Err(Refusal::WrongRegistration.into());
        }
        let id = self
            .writer
            .connection_for_operation(authorization, operation_id)
            .await?
            .ok_or(Refusal::WrongRegistration)?;
        let slot = self.select(authorization, WorkConnectionTarget::Connection(id))?;
        let receipt = self
            .writer
            .receipt(slot.registration, authorization, operation_id)
            .await;
        // After successful admin admission, an operation owned by another
        // actor is indistinguishable from an absent or foreign operation.
        match receipt {
            Ok(Some(receipt)) => checked_audit(slot, authorization, operation_id, &receipt),
            Ok(None) | Err(WriteError::Refused(Refusal::Unauthorized)) => {
                Err(Refusal::WrongRegistration.into())
            }
            Err(error) => Err(error),
        }
    }
}
