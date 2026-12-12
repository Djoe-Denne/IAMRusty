//! Independent login-proof and provisioning writer boundaries.

use crate::provisioning::{Authority, Claim, Head, Reason};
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

/// Durable source ownership, independent of expiring login transactions.
#[async_trait]
pub trait ProvisioningRepository: Send + Sync {
    /// Serialize selection across the organization and return only a committed head.
    /// The caller supplies its trusted authority separately from the reviewed request.
    ///
    /// # Errors
    /// Rejects missing or obsolete authority, conflicting selections and unsafe
    /// cutovers. Unknown commit status is `Reason::Unavailable`.
    async fn claim(&self, authority: Authority, request: &Claim) -> Result<Head, Reason>;
}
