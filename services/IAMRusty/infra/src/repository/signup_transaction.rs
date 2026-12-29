use iam_domain::entity::{
    email_verification::EmailVerification, user::User, user_email::UserEmail,
};
use iam_domain::error::DomainError;
use iam_domain::service::auth_service::SignupTransaction;
use sea_orm::{ActiveModelTrait, DatabaseConnection, Set, TransactionTrait};
use std::sync::Arc;

use super::entity::{user_emails, users};

#[derive(Clone)]
pub struct SignupTransactionImpl {
    db: Arc<DatabaseConnection>,
}

impl SignupTransactionImpl {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }
}

#[async_trait::async_trait]
impl SignupTransaction for SignupTransactionImpl {
    async fn create_incomplete_user_with_verification(
        &self,
        user: User,
        user_email: UserEmail,
        email_verification: EmailVerification,
    ) -> Result<User, DomainError> {
        let txn = self.db.begin().await.map_err(|e| to_domain_error(&e))?;

        let result = async {
            let user_model = users::ActiveModel {
                id: Set(user.id),
                username: Set(user.username.clone()),
                password_hash: Set(user.password_hash.clone()),
                auth_epoch: sea_orm::ActiveValue::NotSet,
                password_failure_count: sea_orm::ActiveValue::NotSet,
                password_sign_in_disabled: sea_orm::ActiveValue::NotSet,
                lifecycle_status: sea_orm::ActiveValue::NotSet,
                suspended_at: sea_orm::ActiveValue::NotSet,
                deletion_requested_at: sea_orm::ActiveValue::NotSet,
                erasure_due_at: sea_orm::ActiveValue::NotSet,
                erased_at: sea_orm::ActiveValue::NotSet,
                avatar_url: Set(user.avatar_url.clone()),
                created_at: Set(user.created_at.naive_utc()),
                updated_at: Set(user.updated_at.naive_utc()),
            };

            user_model
                .insert(&txn)
                .await
                .map_err(|e| to_domain_error(&e))?;

            let email_model = user_emails::ActiveModel {
                id: Set(user_email.id),
                user_id: Set(user_email.user_id),
                email: Set(user_email.email.clone()),
                is_primary: Set(user_email.is_primary),
                is_verified: Set(user_email.is_verified),
                created_at: Set(user_email.created_at.naive_utc()),
                updated_at: Set(user_email.updated_at.naive_utc()),
            };

            email_model
                .insert(&txn)
                .await
                .map_err(|e| to_domain_error(&e))?;

            if user_email.user_id != user.id {
                return Err(DomainError::RepositoryError(
                    "Inconsistent signup address".into(),
                ));
            }
            if email_verification.email != user_email.email {
                return Err(DomainError::RepositoryError(
                    "Inconsistent signup address".into(),
                ));
            }
            crate::transaction::verification::save_digest(
                &txn,
                email_verification,
                user_email.id,
                user.id,
            )
            .await?;

            Ok::<_, DomainError>(user)
        }
        .await;

        match result {
            Ok(user) => {
                txn.commit().await.map_err(|e| to_domain_error(&e))?;
                Ok(user)
            }
            Err(error) => {
                if let Err(rollback_error) = txn.rollback().await {
                    tracing::error!(
                        "failed to rollback IAM signup transaction: {}",
                        rollback_error
                    );
                }
                Err(error)
            }
        }
    }
}

fn to_domain_error(error: &sea_orm::DbErr) -> DomainError {
    DomainError::RepositoryError(error.to_string())
}
