//! Atomic, expiring transactions shared across replicas.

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
