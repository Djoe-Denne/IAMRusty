use async_trait::async_trait;
use iam_domain::entity::email_verification::EmailVerification;
use iam_domain::error::DomainError;
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder};
use std::sync::Arc;

use super::entity::user_email_verification;

/// Read-only repository trait for email verification
#[async_trait]
pub trait EmailVerificationReadRepository: Send + Sync {
    async fn find_by_email_and_token(
        &self,
        email: &str,
        token: &str,
    ) -> Result<Option<EmailVerification>, DomainError>;
    async fn find_by_email(&self, email: &str) -> Result<Option<EmailVerification>, DomainError>;
}

/// `SeaORM` implementation of `EmailVerificationReadRepository`
pub struct SeaOrmEmailVerificationReadRepository {
    db: Arc<DatabaseConnection>,
}

impl SeaOrmEmailVerificationReadRepository {
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Convert `SeaORM` Model to domain `EmailVerification`
    fn to_domain_entity(model: user_email_verification::Model) -> EmailVerification {
        EmailVerification {
            id: model.id,
            email: model.email,
            token_digest: model.token_digest,
            expires_at: model.expires_at.into(),
            created_at: model.created_at.into(),
        }
    }
}

#[async_trait]
impl EmailVerificationReadRepository for SeaOrmEmailVerificationReadRepository {
    async fn find_by_email_and_token(
        &self,
        email: &str,
        token: &str,
    ) -> Result<Option<EmailVerification>, DomainError> {
        // Find the verification token with the farthest expiration date (most recent)
        // This ensures we get the latest token if somehow multiple exist
        let model = user_email_verification::Entity::find()
            .filter(user_email_verification::Column::Email.eq(email))
            .filter(
                user_email_verification::Column::TokenDigest.eq(EmailVerification::digest(token)),
            )
            .filter(user_email_verification::Column::ConsumedAt.is_null())
            .order_by_desc(user_email_verification::Column::ExpiresAt)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::RepositoryError(format!("Failed to find email verification: {e}"))
            })?;

        Ok(model.map(Self::to_domain_entity))
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<EmailVerification>, DomainError> {
        // Find the verification token with the farthest expiration date (most recent)
        // This ensures we get the latest token if multiple exist for the same email
        let model = user_email_verification::Entity::find()
            .filter(user_email_verification::Column::Email.eq(email))
            .filter(user_email_verification::Column::ConsumedAt.is_null())
            .order_by_desc(user_email_verification::Column::ExpiresAt)
            .one(self.db.as_ref())
            .await
            .map_err(|e| {
                DomainError::RepositoryError(format!(
                    "Failed to find email verification by email: {e}"
                ))
            })?;

        Ok(model.map(Self::to_domain_entity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use uuid::Uuid;

    #[test]
    fn test_to_domain_entity() {
        // We can't easily test the repository without a real database connection
        // so let's just test the conversion logic
        let id = Uuid::new_v4();
        let now = Utc::now();
        let expires_at = now + Duration::hours(24);

        let model = user_email_verification::Model {
            id,
            email: "test@example.com".to_string(),
            token_digest: EmailVerification::digest("token123"),
            address_id: Some(Uuid::new_v4()),
            user_id: Some(Uuid::new_v4()),
            consumed_at: None,
            expires_at: expires_at.into(),
            created_at: now.into(),
        };

        // We need a db connection to create the repository, so we'll test this in integration tests
        // For now, just verify the model structure is correct
        assert_eq!(model.id, id);
        assert_eq!(model.email, "test@example.com");
        let row = SeaOrmEmailVerificationReadRepository::to_domain_entity(model);
        assert!(row.matches_token("token123"));
        assert!(!row.matches_token(&row.token_digest));
    }
}
