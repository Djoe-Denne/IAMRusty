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

/// Runtime `PostgreSQL` role privileges observed on a live connection pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresRoleSecurity {
    /// Connected `current_user` role name.
    pub role_name: String,
    /// Whether `pg_roles.rolsuper` is set for `current_user`.
    pub is_superuser: bool,
    /// Whether `pg_roles.rolbypassrls` is set for `current_user`.
    pub can_bypass_rls: bool,
}

/// Inspect the connected `PostgreSQL` role's `rolsuper` and `rolbypassrls` flags.
///
/// # Errors
/// Returns [`VaultError::Storage`] when `pg_roles` cannot be queried or decoded.
pub async fn inspect_postgres_role(
    db: &DatabaseConnection,
) -> Result<PostgresRoleSecurity, VaultError> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_user::text AS role_name, rolsuper, rolbypassrls \
             FROM pg_roles WHERE rolname = current_user",
        ))
        .await
        .map_err(|_| VaultError::Storage)?
        .ok_or(VaultError::Storage)?;
    let role_name: String = row
        .try_get("", "role_name")
        .map_err(|_| VaultError::Storage)?;
    let is_superuser: bool = row
        .try_get("", "rolsuper")
        .map_err(|_| VaultError::Storage)?;
    let can_bypass_rls: bool = row
        .try_get("", "rolbypassrls")
        .map_err(|_| VaultError::Storage)?;
    Ok(PostgresRoleSecurity {
        role_name,
        is_superuser,
        can_bypass_rls,
    })
}

/// Enforce `HARDENED-008` on a service's live `PostgreSQL` connections.
///
/// In hardened runtimes (`k6` and production), refuses startup if the connected
/// write or optional read-replica role is a superuser or has `BYPASSRLS`.
///
/// # Errors
/// Returns an error if role inspection fails or `HARDENED-008` rejects the role.
pub async fn enforce_runtime_postgres_role(
    service: &str,
    write_db: &DatabaseConnection,
    read_db: Option<&DatabaseConnection>,
    run_env: Option<&str>,
) -> anyhow::Result<()> {
    let mut checklist = security_invariants::StartupChecklist::new(service, run_env);
    if checklist.profile() == security_invariants::RuntimeProfile::Local {
        return Ok(());
    }
    let write_role = inspect_postgres_role(write_db)
        .await
        .map_err(|_| anyhow::anyhow!("Failed to inspect PostgreSQL runtime role for {service}"))?;
    checklist = checklist.rule_postgres_nobypassrls(
        &write_role.role_name,
        write_role.is_superuser,
        write_role.can_bypass_rls,
    );
    if let Some(replica_db) = read_db {
        let read_role = inspect_postgres_role(replica_db).await.map_err(|_| {
            anyhow::anyhow!("Failed to inspect PostgreSQL read replica role for {service}")
        })?;
        checklist = checklist.rule_postgres_nobypassrls(
            &read_role.role_name,
            read_role.is_superuser,
            read_role.can_bypass_rls,
        );
    }
    checklist.enforce()?;
    Ok(())
}

/// Enforce `HARDENED-008` using the current process `RUN_ENV` environment variable.
///
/// # Errors
/// Returns an error if role inspection fails or `HARDENED-008` rejects the role.
pub async fn enforce_process_postgres_role(
    service: &str,
    write_db: &DatabaseConnection,
    read_db: Option<&DatabaseConnection>,
) -> anyhow::Result<()> {
    let run_env = std::env::var("RUN_ENV").ok();
    enforce_runtime_postgres_role(service, write_db, read_db, run_env.as_deref()).await
}

const ALLOWED_RLS_KEYS: &[&str] = &[
    "app.current_org_id",
    "app.current_org_ids",
    "app.current_user_id",
    "app.current_issuer",
    "app.current_project_id",
    "app.current_project_ids",
    "app.current_component_id",
    "app.current_invitation_token_digest",
    "app.current_record_id",
];

/// Return `true` when `key` is an allowlisted transaction-local RLS GUC and `value` is non-blank.
#[must_use]
pub fn is_allowed_rls_setting(key: &str, value: &str) -> bool {
    ALLOWED_RLS_KEYS.contains(&key) && !value.trim().is_empty()
}

/// Install an allowlisted transaction-local `app.current_*` RLS setting with
/// readback verification on an active `PostgreSQL` transaction.
///
/// # Errors
/// Returns [`VaultError::Denied`] for disallowed setting names or empty values,
/// or [`VaultError::Storage`] on DB failure or readback mismatch.
pub async fn set_rls_setting(
    transaction: &DatabaseTransaction,
    key: &str,
    value: &str,
) -> Result<(), VaultError> {
    if !is_allowed_rls_setting(key, value) {
        return Err(VaultError::Denied);
    }
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config($1, $2, true) AS rls_scope",
            [key.into(), value.into()],
        ))
        .await
        .map_err(|_| VaultError::Storage)?
        .ok_or(VaultError::Storage)?;
    let installed: String = row
        .try_get("", "rls_scope")
        .map_err(|_| VaultError::Storage)?;
    if installed != value {
        return Err(VaultError::Storage);
    }
    Ok(())
}

/// Install a transaction-local `app.current_org_id` scalar scope with readback
/// verification on an already-open `PostgreSQL` transaction (such as an
/// authorization journal snapshot).
///
/// # Errors
/// Returns [`VaultError::Denied`] for nil IDs or [`VaultError::Storage`] on DB failure.
pub async fn set_org_scope(
    transaction: &DatabaseTransaction,
    organization_id: Uuid,
) -> Result<(), VaultError> {
    if organization_id.is_nil() {
        return Err(VaultError::Denied);
    }
    set_rls_setting(
        transaction,
        "app.current_org_id",
        &organization_id.to_string(),
    )
    .await
}

/// Format a non-empty deduplicated slice of non-nil UUIDs as a `PostgreSQL`
/// `uuid[]` array literal (`{u1,u2,...}`) for purely scalar `= ANY(...)` RLS checks.
#[must_use]
pub fn format_uuid_array(ids: &[Uuid]) -> String {
    let mut unique = std::collections::BTreeSet::new();
    for id in ids {
        if !id.is_nil() {
            unique.insert(*id);
        }
    }
    let mut out = String::from("{");
    for (idx, id) in unique.into_iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&id.to_string());
    }
    out.push('}');
    out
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

    #[tokio::test]
    async fn inspect_postgres_role_and_rls_setting_helpers_fail_closed() {
        use super::{format_uuid_array, inspect_postgres_role, set_org_scope, set_rls_setting};

        let id_a = Uuid::from_u128(1);
        let id_b = Uuid::from_u128(2);
        assert_eq!(
            format_uuid_array(&[id_b, Uuid::nil(), id_a, id_b]),
            format!("{{{id_a},{id_b}}}")
        );
        assert_eq!(format_uuid_array(&[Uuid::nil()]), "{}");

        let role_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![BTreeMap::from([
                (
                    "role_name".to_owned(),
                    sea_orm::Value::from("hive_app".to_owned()),
                ),
                ("rolsuper".to_owned(), sea_orm::Value::from(false)),
                ("rolbypassrls".to_owned(), sea_orm::Value::from(false)),
            ])]])
            .into_connection();
        let role = inspect_postgres_role(&role_db).await.unwrap();
        assert_eq!(role.role_name, "hive_app");
        assert!(!role.is_superuser && !role.can_bypass_rls);

        let org = Uuid::new_v4();
        let other = Uuid::new_v4();
        let setting_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([
                vec![row("rls_scope", &org.to_string())],
                vec![row("rls_scope", &other.to_string())],
                vec![],
            ])
            .into_connection();
        let txn = setting_db.begin().await.unwrap();
        assert_eq!(
            set_org_scope(&txn, Uuid::nil()).await,
            Err(VaultError::Denied)
        );
        assert_eq!(
            set_rls_setting(&txn, "app.disallowed_key", "x").await,
            Err(VaultError::Denied)
        );
        assert_eq!(
            set_rls_setting(&txn, "app.current_org_id", "   ").await,
            Err(VaultError::Denied)
        );
        assert_eq!(set_org_scope(&txn, org).await, Ok(()));
        assert_eq!(set_org_scope(&txn, org).await, Err(VaultError::Storage));
        assert_eq!(set_org_scope(&txn, org).await, Err(VaultError::Storage));
    }

    #[tokio::test]
    async fn enforce_runtime_postgres_role_blocks_bypassrls_and_superusers_in_hardened_modes() {
        use super::enforce_runtime_postgres_role;

        let role_row = |name: &str, superuser: bool, bypass: bool| {
            vec![BTreeMap::from([
                (
                    "role_name".to_owned(),
                    sea_orm::Value::from(name.to_owned()),
                ),
                ("rolsuper".to_owned(), sea_orm::Value::from(superuser)),
                ("rolbypassrls".to_owned(), sea_orm::Value::from(bypass)),
            ])]
        };

        // Local profile skips inspection without hitting the database.
        let empty_db = MockDatabase::new(DbBackend::Postgres).into_connection();
        assert!(
            enforce_runtime_postgres_role("hive", &empty_db, None, Some("development"))
                .await
                .is_ok()
        );

        // Hardened k6 accepts least-privilege write + read-replica roles.
        let ok_write = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("hive_app", false, false)])
            .into_connection();
        let ok_read = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("hive_app", false, false)])
            .into_connection();
        assert!(
            enforce_runtime_postgres_role("hive", &ok_write, Some(&ok_read), Some("k6"))
                .await
                .is_ok()
        );

        // Hardened k6 rejects superuser write connection.
        let super_write = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("postgres", true, true)])
            .into_connection();
        let err = enforce_runtime_postgres_role("hive", &super_write, None, Some("k6"))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("HARDENED-008"), "{err}");

        // Hardened production rejects BYPASSRLS read replica even when write is least-privilege.
        let ok_write_2 = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("manifesto_app", false, false)])
            .into_connection();
        let bypass_read = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("manifesto_ro", false, true)])
            .into_connection();
        assert!(enforce_runtime_postgres_role(
            "manifesto",
            &ok_write_2,
            Some(&bypass_read),
            Some("production")
        )
        .await
        .is_err());

        // Role query errors fail closed in hardened modes.
        let err_db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([Vec::<BTreeMap<String, sea_orm::Value>>::new()])
            .into_connection();
        assert!(
            enforce_runtime_postgres_role("telegraph", &err_db, None, Some("production"))
                .await
                .is_err()
        );
        // Process wrapper delegates cleanly using current process RUN_ENV.
        let proc_ok = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([role_row("hive_app", false, false)])
            .into_connection();
        assert!(super::enforce_process_postgres_role("hive", &proc_ok, None)
            .await
            .is_ok());
    }
}
