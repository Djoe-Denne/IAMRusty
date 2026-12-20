//! Independent login-proof and provisioning writer boundaries.

use crate::provisioning::{
    scim, Authority, Claim, Coverage, Cut, Head, Input, Reason, Receipt, Report,
};
use crate::{Failure, Transaction};
use async_trait::async_trait;

/// The storage key binds a random handle, connection and operation.
#[async_trait]
pub trait TransactionRepository: Send + Sync {
    /// # Errors
    /// A duplicate key or an unavailable writer prevents publication.
    async fn insert(&self, key: &str, value: Transaction) -> Result<(), Failure>;

    /// # Errors
    /// Missing, expired or already consumed entries fail closed.
    async fn take(&self, key: &str) -> Result<Transaction, Failure>;
}

/// Confirmed writer result, never downstream enforcement status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Committed {
    /// Original source receipt, including pending and replay outcomes.
    Source(Receipt),
    /// Committed administrator decision.
    Control(Report),
}

/// Durable source ownership, independent of expiring login transactions.
#[async_trait]
pub trait ProvisioningRepository: Send + Sync {
    /// Read or conditionally update the provisioner's selected population.
    ///
    /// # Errors
    /// Refuses unconfirmed bindings, conflicting writes and unavailable commits.
    async fn scim(
        &self,
        authority: Authority,
        request: &scim::Request,
    ) -> Result<scim::Reply, scim::Problem>;

    /// Serialize selection across the organization and return only a committed head.
    /// The caller supplies its trusted authority separately from the reviewed request.
    ///
    /// # Errors
    /// Rejects missing or obsolete authority, conflicting selections and unsafe
    /// cutovers. Unknown commit status is `Reason::Unavailable`.
    async fn claim(&self, authority: Authority, request: &Claim) -> Result<Head, Reason>;

    /// Retain immutable cumulative run evidence without publishing it.
    ///
    /// # Errors
    /// Rejects foreign, stale, inconsistent or oversized evidence and storage failures.
    async fn stage(
        &self,
        authority: Authority,
        cut: &Cut,
        coverage: Coverage,
    ) -> Result<(), Reason>;

    /// Apply one admitted source operation or administrator control under the writer fence.
    ///
    /// # Errors
    /// Returns the reducer refusal or `Reason::Unavailable` for unknown commit status.
    async fn apply(&self, authority: Authority, input: &Input) -> Result<Committed, Reason>;

    /// Redrive only the persisted successor of the current cursor. Repeat after each commit.
    ///
    /// # Errors
    /// Refuses unauthorized, inconsistent or no longer applicable pending work.
    async fn drain_next(&self, authority: Authority) -> Result<Option<Receipt>, Reason>;
}
