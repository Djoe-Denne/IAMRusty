//! Transaction-local `PostgreSQL` scope for service-owned organization data.
use crate::{TenantAuthority, VaultError, VerifiedTenantCap};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, Statement,
    TransactionTrait,
};
use uuid::Uuid;

/// A checked scope and the exact transaction on which it was installed.
///
/// The service may borrow this transaction for its trusted repository SQL.
/// Commit and rollback consume the handle; early return drops the transaction.
///
/// ```compile_fail
/// use sea_orm::DatabaseConnection;
/// use tenant_vault::{TenantAuthority, VerifiedTenantCap};
/// async fn reuse<A: TenantAuthority>(cap: VerifiedTenantCap<A>, db: &DatabaseConnection) {
///     let _first = cap.begin(db).await;
///     let _second = cap.begin(db).await;
/// }
/// ```
#[must_use]
pub struct ScopedTenantTxn<A> {
    cap: VerifiedTenantCap<A>,
    transaction: DatabaseTransaction,
}

impl<A: TenantAuthority> VerifiedTenantCap<A> {
    /// Start a new `READ COMMITTED` transaction and initialize its scalar
    /// tenant setting before exposing any query handle.
    ///
    /// # Errors
    /// Returns `Storage` if the writer cannot begin or confirm the exact setting.
    pub async fn begin(self, db: &DatabaseConnection) -> Result<ScopedTenantTxn<A>, VaultError> {
        let transaction = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .map_err(|_| VaultError::Storage)?;
        let owner = self.organization.to_string();
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('app.current_org_id', $1, true) AS tenant_scope",
                [owner.as_str().into()],
            ))
            .await
            .map_err(|_| VaultError::Storage)?
            .ok_or(VaultError::Storage)?;
        let installed: String = row
            .try_get("", "tenant_scope")
            .map_err(|_| VaultError::Storage)?;
        if installed != owner {
            return Err(VaultError::Storage);
        }
        Ok(ScopedTenantTxn {
            cap: self,
            transaction,
        })
    }
}

impl<A> ScopedTenantTxn<A> {
    /// The organization attached to this transaction.
    #[must_use]
    pub const fn organization(&self) -> Uuid {
        self.cap.organization
    }

    /// Borrow the initialized transaction, never the underlying pool.
    #[must_use]
    pub const fn transaction(&self) -> &DatabaseTransaction {
        &self.transaction
    }

    /// Commit the work and end the local scope.
    ///
    /// # Errors
    /// Returns `Storage` on a failed commit.
    pub async fn commit(self) -> Result<(), VaultError> {
        self.transaction
            .commit()
            .await
            .map_err(|_| VaultError::Storage)
    }

    /// Roll back the work and end the local scope.
    ///
    /// # Errors
    /// Returns `Storage` on a failed rollback.
    pub async fn rollback(self) -> Result<(), VaultError> {
        self.transaction
            .rollback()
            .await
            .map_err(|_| VaultError::Storage)
    }
}
