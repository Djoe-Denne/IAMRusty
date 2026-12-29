//! Credential mutation shares the account row lock with browser admission.

use async_trait::async_trait;
use iam_domain::{
    entity::{token::parse_auth_epoch, user::User},
    error::DomainError,
    port::repository::AuthenticationSessionWriter,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    DbBackend, DbErr, EntityTrait, QueryFilter, QuerySelect, Set, Statement, TransactionTrait,
};
use std::sync::Arc;
use uuid::Uuid;

use super::entity::{password_reset_tokens, users};
use super::user_read::UserReadRepositoryImpl;

const PASSWORD_FAILURE_LIMIT: i32 = 10;

pub struct SeaOrmAuthenticationSessionWriter {
    writer: Arc<DatabaseConnection>,
    delivery: Option<delivery_envelope::SealingKey>,
}

impl SeaOrmAuthenticationSessionWriter {
    #[must_use]
    pub const fn new(writer: Arc<DatabaseConnection>) -> Self {
        Self {
            writer,
            delivery: None,
        }
    }

    #[must_use]
    pub const fn with_delivery(mut self, key: Option<delivery_envelope::SealingKey>) -> Self {
        self.delivery = key;
        self
    }
}

/// Serialize credential and browser session mutations on the account writer.
pub(crate) async fn lock_user(
    tx: &DatabaseTransaction,
    user_id: Uuid,
) -> Result<users::Model, DbErr> {
    users::Entity::find_by_id(user_id)
        .lock_exclusive()
        .one(tx)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound("session owner not found".into()))
}

fn storage_error(_: DbErr) -> DomainError {
    DomainError::RepositoryError("authentication session transaction failed".into())
}

pub(crate) fn read_epoch(value: &str) -> Result<u64, DbErr> {
    parse_auth_epoch(value)
        .ok_or_else(|| DbErr::Custom("invalid stored authentication epoch".into()))
}

#[async_trait]
impl AuthenticationSessionWriter for SeaOrmAuthenticationSessionWriter {
    async fn find_password_user(&self, user_id: Uuid) -> Result<Option<User>, DomainError> {
        users::Entity::find_by_id(user_id)
            .filter(users::Column::PasswordSignInDisabled.eq(false))
            .filter(users::Column::LifecycleStatus.eq("active"))
            .filter(users::Column::PasswordHash.is_not_null())
            .one(self.writer.as_ref())
            .await
            .map_err(storage_error)?
            .map(UserReadRepositoryImpl::to_domain)
            .transpose()
            .map_err(storage_error)
    }

    async fn upgrade_password_binding(
        &self,
        user_id: Uuid,
        expected_epoch: u64,
        expected: &str,
        replacement: &str,
    ) -> Result<bool, DomainError> {
        let changed = self
            .writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE users SET password_hash=$4, updated_at=clock_timestamp()
             WHERE id=$1 AND auth_epoch=$2 AND password_hash=$3
               AND NOT password_sign_in_disabled AND lifecycle_status='active'",
                [
                    user_id.into(),
                    expected_epoch.to_string().into(),
                    expected.to_owned().into(),
                    replacement.to_owned().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        Ok(changed.rows_affected() == 1)
    }

    async fn record_password_mismatch(
        &self,
        user_id: Uuid,
        expected_password_hash: &str,
    ) -> Result<(), DomainError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.password_sign_in_disabled
            || user.password_hash.as_deref() != Some(expected_password_hash)
        {
            return Ok(());
        }
        let count = user
            .password_failure_count
            .saturating_add(1)
            .min(PASSWORD_FAILURE_LIMIT);
        let mut updated: users::ActiveModel = user.into();
        updated.password_failure_count = Set(count);
        updated.password_sign_in_disabled = Set(count == PASSWORD_FAILURE_LIMIT);
        updated.update(&tx).await.map_err(storage_error)?;
        if count == PASSWORD_FAILURE_LIMIT {
            tx.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO iam_totp_notices(user_id)
                 SELECT $1::uuid WHERE NOT EXISTS (SELECT 1 FROM totp_credentials
                       WHERE user_id = $1 AND last_used_step IS NOT NULL)
                 ON CONFLICT (user_id) DO NOTHING",
                [user_id.into()],
            ))
            .await
            .map_err(storage_error)?;
        }
        tx.commit().await.map_err(storage_error)
    }

    async fn can_continue_password_registration(
        &self,
        user_id: Uuid,
        expected_password_hash: &str,
    ) -> Result<bool, DomainError> {
        let current = self.find_password_user(user_id).await?;
        Ok(current.is_some_and(|user| {
            user.username.is_none() && user.password_hash.as_deref() == Some(expected_password_hash)
        }))
    }

    async fn complete_registration(
        &self,
        user_id: Uuid,
        expected_password_hash: Option<String>,
        username: String,
        expected_password_epoch: u64,
    ) -> Result<User, DomainError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.password_hash != expected_password_hash || user.username.is_some() {
            return Err(DomainError::InvalidToken);
        }
        let auth_epoch = read_epoch(&user.auth_epoch).map_err(storage_error)?;
        if expected_password_epoch != auth_epoch {
            return Err(DomainError::InvalidToken);
        }
        let mut updated: users::ActiveModel = user.into();
        updated.username = Set(Some(username));
        updated.updated_at = Set(chrono::Utc::now().naive_utc());
        let updated = updated.update(&tx).await.map_err(|error| {
            if super::user_write::is_username_conflict(&error) {
                DomainError::UsernameTaken
            } else {
                storage_error(error)
            }
        })?;
        crate::transaction::verification::registration(&tx, user_id, self.delivery.as_ref())
            .await?;
        tx.commit().await.map_err(storage_error)?;
        Ok(iam_domain::entity::user::User {
            id: updated.id,
            username: updated.username,
            password_hash: updated.password_hash,
            auth_epoch,
            lifecycle_status: iam_domain::entity::user::AccountLifecycleStatus::Active,
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
            avatar_url: updated.avatar_url,
            created_at: chrono::DateTime::from_naive_utc_and_offset(
                updated.created_at,
                chrono::Utc,
            ),
            updated_at: chrono::DateTime::from_naive_utc_and_offset(
                updated.updated_at,
                chrono::Utc,
            ),
        })
    }

    async fn change_password(
        &self,
        user_id: Uuid,
        expected_password_hash: Option<String>,
        new_password_hash: String,
    ) -> Result<(), DomainError> {
        self.write_password(user_id, expected_password_hash, new_password_hash, None)
            .await
    }

    async fn recover_password(
        &self,
        user_id: Uuid,
        expected_password_hash: Option<String>,
        new_password_hash: String,
        reset_token_hash: String,
    ) -> Result<(), DomainError> {
        self.write_password(
            user_id,
            expected_password_hash,
            new_password_hash,
            Some(reset_token_hash),
        )
        .await
    }
}

impl SeaOrmAuthenticationSessionWriter {
    async fn write_password(
        &self,
        user_id: Uuid,
        expected_password_hash: Option<String>,
        new_password_hash: String,
        reset_token_hash: Option<String>,
    ) -> Result<(), DomainError> {
        let tx = self.writer.begin().await.map_err(storage_error)?;
        let user = lock_user(&tx, user_id).await.map_err(storage_error)?;
        if user.lifecycle_status != "active" || user.password_hash != expected_password_hash {
            return Err(DomainError::InvalidToken);
        }
        let next_epoch = if let Some(hash) = reset_token_hash {
            // Revalidate on the writer inside the same critical section. A stale
            // read-replica token or simultaneous callback cannot win twice.
            let valid = password_reset_tokens::Entity::find()
                .filter(password_reset_tokens::Column::UserId.eq(user_id))
                .filter(password_reset_tokens::Column::TokenHash.eq(hash))
                .filter(password_reset_tokens::Column::UsedAt.is_null())
                .filter(password_reset_tokens::Column::ExpiresAt.gt(chrono::Utc::now()))
                .one(&tx)
                .await
                .map_err(storage_error)?;
            if valid.is_none() {
                return Err(DomainError::InvalidToken);
            }
            Some(
                read_epoch(&user.auth_epoch)
                    .map_err(storage_error)?
                    .checked_add(1)
                    .ok_or_else(|| {
                        DomainError::RepositoryError("authentication epoch exhausted".into())
                    })?,
            )
        } else if expected_password_hash.is_none() {
            return Err(DomainError::InvalidToken);
        } else {
            None
        };
        let clear_streak = !user.password_sign_in_disabled && user.password_failure_count != 0;
        let mut updated: users::ActiveModel = user.into();
        if let Some(epoch) = next_epoch {
            updated.auth_epoch = Set(epoch.to_string());
            updated.password_sign_in_disabled = Set(false);
            updated.password_failure_count = Set(0);
        } else if clear_streak {
            updated.password_failure_count = Set(0);
        }
        updated.password_hash = Set(Some(new_password_hash));
        updated.updated_at = Set(chrono::Utc::now().naive_utc());
        updated.update(&tx).await.map_err(storage_error)?;
        password_reset_tokens::Entity::delete_many()
            .filter(password_reset_tokens::Column::UserId.eq(user_id))
            .exec(&tx)
            .await
            .map_err(storage_error)?;
        tx.commit().await.map_err(storage_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{DbBackend, MockDatabase};

    fn owner(user_id: Uuid, hash: &str) -> users::Model {
        let now = chrono::Utc::now().naive_utc();
        users::Model {
            id: user_id,
            username: Some("registered".into()),
            avatar_url: None,
            created_at: now,
            updated_at: now,
            password_hash: Some(hash.into()),
            auth_epoch: "0".into(),
            password_failure_count: 0,
            password_sign_in_disabled: false,
            lifecycle_status: "active".into(),
            suspended_at: None,
            deletion_requested_at: None,
            erasure_due_at: None,
            erased_at: None,
        }
    }

    #[tokio::test]
    async fn complete_registration_rejects_stale_epoch_before_any_mutation() {
        let user_id = Uuid::new_v4();
        let mut user = owner(user_id, "current-password-proof");
        user.username = None;
        user.auth_epoch = "1".into();
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![user.clone()], vec![user]])
                .into_connection(),
        );
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        let result = writer
            .complete_registration(
                user_id,
                Some("current-password-proof".into()),
                "registered".into(),
                0,
            )
            .await;
        assert!(matches!(result, Err(DomainError::InvalidToken)));
        drop(writer);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("FOR UPDATE"));
        assert!(!log.contains("UPDATE "));
        assert!(!log.contains("INSERT INTO"));
        assert!(log.contains("ROLLBACK"));
        assert!(!log.contains("COMMIT"));
    }

    #[tokio::test]
    async fn exhausted_recovery_epoch_never_updates_password_or_purges_sessions() {
        let user_id = Uuid::new_v4();
        let mut user = owner(user_id, "old");
        user.auth_epoch = u64::MAX.to_string();
        let now = chrono::Utc::now();
        let proof = password_reset_tokens::Model {
            id: Uuid::new_v4(),
            user_id,
            token_hash: "valid-proof".into(),
            created_at: now,
            expires_at: now + chrono::Duration::minutes(10),
            used_at: None,
        };
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![user]])
                .append_query_results([vec![proof]])
                .into_connection(),
        );
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        assert!(matches!(
            writer
                .recover_password(user_id, Some("old".into()), "new".into(), "valid-proof".into())
                .await,
            Err(DomainError::RepositoryError(message)) if message == "authentication epoch exhausted"
        ));
        drop(writer);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(!log.contains("UPDATE "));
        assert!(!log.contains("DELETE FROM"));
        assert!(!log.contains("COMMIT"));
    }

    #[tokio::test]
    async fn registration_username_write_failure_is_not_reported_as_a_collision() {
        let id = Uuid::new_v4();
        let mut applicant = owner(id, "current-hash");
        applicant.username = None;
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![applicant]])
                .append_query_errors([DbErr::Custom("private username update error".into())])
                .into_connection(),
        );
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        let result = writer
            .complete_registration(id, Some("current-hash".into()), "requested".into(), 0)
            .await;
        assert!(matches!(result, Err(DomainError::RepositoryError(message))
            if message == "authentication session transaction failed"));
        drop(writer);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("UPDATE"));
        assert!(log.contains("ROLLBACK"));
        assert!(!log.contains("INSERT INTO"));
    }

    #[tokio::test]
    async fn complete_registration_stale_hash_or_existing_username_never_mutates() {
        for existing_username in [false, true] {
            let id = Uuid::new_v4();
            let mut current = owner(id, "current-hash");
            if !existing_username {
                current.username = None;
            }
            let db = Arc::new(
                MockDatabase::new(DbBackend::Postgres)
                    .append_query_results([vec![current]])
                    .into_connection(),
            );
            let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
            let proof = if existing_username {
                "current-hash"
            } else {
                "stale-hash"
            };
            assert!(matches!(
                writer
                    .complete_registration(id, Some(proof.into()), "requested".into(), 0,)
                    .await,
                Err(DomainError::InvalidToken)
            ));
            drop(writer);
            let transactions = Arc::try_unwrap(db).unwrap().into_transaction_log();
            assert_eq!(transactions.len(), 1);
            let log = format!("{transactions:?}").replace("\\\"", "\"");
            assert!(log.contains("FOR UPDATE"));
            assert!(!log.contains("UPDATE \"users\""));
            assert!(!log.contains("INSERT INTO"));
            assert!(log.contains("ROLLBACK"));
            assert!(!log.contains("COMMIT"));
        }
    }

    #[tokio::test]
    async fn stale_authenticated_reset_never_changes_password_or_purges_sessions() {
        let id = Uuid::new_v4();
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![owner(id, "already-reset")]])
                .into_connection(),
        );
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        assert!(writer
            .change_password(id, Some("old-proof".into()), "proposed".into())
            .await
            .is_err());
        drop(writer);
        let log = format!("{:?}", Arc::try_unwrap(db).unwrap().into_transaction_log());
        assert!(log.contains("FOR UPDATE"));
        assert!(!log.contains("UPDATE \"users\""));
        assert!(!log.contains("DELETE"));
    }

    #[tokio::test]
    async fn password_update_and_recovery_proof_deletion_share_one_committed_transaction() {
        use sea_orm::MockExecResult;
        let id = Uuid::new_v4();
        let mut updated = owner(id, "new-hash");
        updated.updated_at = chrono::Utc::now().naive_utc();
        let db = Arc::new(
            MockDatabase::new(DbBackend::Postgres)
                .append_query_results([vec![owner(id, "old-hash")], vec![updated]])
                .append_exec_results([MockExecResult {
                    last_insert_id: 0,
                    rows_affected: 2,
                }])
                .into_connection(),
        );
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        writer
            .change_password(id, Some("old-hash".into()), "new-hash".into())
            .await
            .unwrap();
        drop(writer);
        let transactions = Arc::try_unwrap(db).unwrap().into_transaction_log();
        assert_eq!(transactions.len(), 1);
        let log = format!("{transactions:?}");
        assert!(log.contains("FOR UPDATE"));
        assert!(!log.contains("refresh_tokens"));
        assert!(log.contains("password_reset_tokens"));
        assert_eq!(log.matches("DELETE FROM").count(), 1);
        assert!(log.contains("COMMIT"));
    }
}
