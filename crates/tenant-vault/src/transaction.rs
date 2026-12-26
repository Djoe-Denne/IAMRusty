//! Transaction-local `PostgreSQL` scope for service-owned organization data.
use crate::{TenantAuthority, UserAuthority, VaultError, VerifiedTenantCap, VerifiedUserCap};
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

/// A checked principal user scope and the exact transaction on which
/// `app.current_user_id` was installed for purely scalar PostgreSQL RLS.
///
/// ```compile_fail
/// use sea_orm::DatabaseConnection;
/// use tenant_vault::{UserAuthority, VerifiedUserCap};
/// async fn reuse<A: UserAuthority>(cap: VerifiedUserCap<A>, db: &DatabaseConnection) {
///     let _first = cap.begin(db).await;
///     let _second = cap.begin(db).await;
/// }
/// ```
#[must_use]
pub struct ScopedUserTxn<A> {
    cap: VerifiedUserCap<A>,
    transaction: DatabaseTransaction,
}

impl<A: UserAuthority> VerifiedUserCap<A> {
    /// Start a new `READ COMMITTED` transaction and initialize its scalar
    /// `app.current_user_id` setting with readback verification.
    ///
    /// # Errors
    /// Returns `Storage` if the writer cannot begin or confirm the exact setting.
    pub async fn begin(self, db: &DatabaseConnection) -> Result<ScopedUserTxn<A>, VaultError> {
        let transaction = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .map_err(|_| VaultError::Storage)?;
        let principal = self.user.to_string();
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('app.current_user_id', $1, true) AS user_scope",
                [principal.as_str().into()],
            ))
            .await
            .map_err(|_| VaultError::Storage)?
            .ok_or(VaultError::Storage)?;
        let installed: String = row
            .try_get("", "user_scope")
            .map_err(|_| VaultError::Storage)?;
        if installed != principal {
            return Err(VaultError::Storage);
        }
        Ok(ScopedUserTxn {
            cap: self,
            transaction,
        })
    }
}

impl<A> ScopedUserTxn<A> {
    /// The principal user attached to this transaction.
    #[must_use]
    pub const fn user(&self) -> Uuid {
        self.cap.user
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

/// Install a transaction-local `app.current_project_id` scalar scope with readback
/// verification on an active PostgreSQL transaction.
///
/// # Errors
/// Returns [`VaultError::Denied`] for nil IDs or [`VaultError::Storage`] on DB failure.
pub async fn set_project_scope(
    transaction: &DatabaseTransaction,
    project_id: Uuid,
) -> Result<(), VaultError> {
    if project_id.is_nil() {
        return Err(VaultError::Denied);
    }
    let scope = project_id.to_string();
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('app.current_project_id', $1, true) AS project_scope",
            [scope.as_str().into()],
        ))
        .await
        .map_err(|_| VaultError::Storage)?
        .ok_or(VaultError::Storage)?;
    let installed: String = row
        .try_get("", "project_scope")
        .map_err(|_| VaultError::Storage)?;
    if installed != scope {
        return Err(VaultError::Storage);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{set_project_scope, UserAuthority, VaultError, VerifiedUserCap};
    use sea_orm::{DbBackend, MockDatabase, TransactionTrait as _};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    struct TestUser(Uuid);
    impl UserAuthority for TestUser {
        fn current_user(&self) -> Option<Uuid> {
            Some(self.0)
        }
    }

    fn row(col: &str, value: &str) -> BTreeMap<String, sea_orm::Value> {
        BTreeMap::from([(col.to_owned(), sea_orm::Value::from(value.to_owned()))])
    }

    #[tokio::test]
    async fn scoped_user_txn_verifies_readback_and_supports_commit_and_rollback() {
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();

        let db_commit = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row("user_scope", &user.to_string())]])
            .into_connection();
        let cap = VerifiedUserCap::verify(&TestUser(user), user).unwrap();
        let scoped = cap.begin(&db_commit).await.unwrap();
        assert_eq!(scoped.user(), user);
        let _ = scoped.transaction();
        scoped.commit().await.unwrap();

        let db_rollback = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row("user_scope", &user.to_string())]])
            .into_connection();
        let scoped_rb = VerifiedUserCap::verify(&TestUser(user), user)
            .unwrap()
            .begin(&db_rollback)
            .await
            .unwrap();
        scoped_rb.rollback().await.unwrap();

        let db_mismatch = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![row("user_scope", &other.to_string())]])
            .into_connection();
        assert_eq!(
            VerifiedUserCap::verify(&TestUser(user), user)
                .unwrap()
                .begin(&db_mismatch)
                .await
                .err(),
            Some(VaultError::Storage)
        );

        let db_empty = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .into_connection();
        assert_eq!(
            VerifiedUserCap::verify(&TestUser(user), user)
                .unwrap()
                .begin(&db_empty)
                .await
                .err(),
            Some(VaultError::Storage)
        );
    }

    #[tokio::test]
    async fn set_project_scope_rejects_nil_and_mismatched_readback() {
        let project = Uuid::new_v4();
        let other = Uuid::new_v4();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row("project_scope", &project.to_string())],
                vec![row("project_scope", &other.to_string())],
                vec![],
            ])
            .into_connection();
        let txn = db.begin().await.unwrap();
        assert_eq!(
            set_project_scope(&txn, Uuid::nil()).await,
            Err(VaultError::Denied)
        );
        assert_eq!(set_project_scope(&txn, project).await, Ok(()));
        assert_eq!(
            set_project_scope(&txn, project).await,
            Err(VaultError::Storage)
        );
        assert_eq!(
            set_project_scope(&txn, project).await,
            Err(VaultError::Storage)
        );
    }
}
