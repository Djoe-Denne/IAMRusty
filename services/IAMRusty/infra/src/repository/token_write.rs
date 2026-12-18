use async_trait::async_trait;
use chrono::Utc;
use iam_domain::entity::provider::{Provider, ProviderTokens};
use iam_domain::port::repository::TokenWriteRepository;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, DbErr, EntityTrait,
    QueryFilter, Set,
};
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{prelude::ProviderTokens as ProviderTokensEntity, provider_tokens};

/// `SeaORM` implementation of `TokenWriteRepository`
#[derive(Clone)]
pub struct TokenWriteRepositoryImpl {
    db: Arc<DatabaseConnection>,
}

impl TokenWriteRepositoryImpl {
    /// Create a new `TokenWriteRepositoryImpl`
    #[must_use]
    pub const fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    /// Convert domain `ProviderTokens` to a database model
    fn to_model(
        user_id: Uuid,
        provider: &Provider,
        provider_user_id: String,
        tokens: &ProviderTokens,
    ) -> provider_tokens::ActiveModel {
        provider_tokens::ActiveModel {
            id: ActiveValue::default(), // Auto-generated
            user_id: Set(user_id),
            provider: Set(provider.as_str().to_string()),
            provider_user_id: Set(provider_user_id),
            access_token: Set(Some(tokens.access_token.clone())),
            work_connection_id: Set(None),
            refresh_token: Set(tokens.refresh_token.clone()),
            expires_in: Set(tokens
                .expires_in
                .map(|e| i32::try_from(e).unwrap_or(i32::MAX))),
            created_at: Set(Utc::now().naive_utc()),
            updated_at: Set(Utc::now().naive_utc()),
        }
    }
}

#[async_trait]
impl TokenWriteRepository for TokenWriteRepositoryImpl {
    type Error = DbErr;

    async fn save_provider_tokens(
        &self,
        user_id: Uuid,
        provider: &Provider,
        provider_user_id: String,
        tokens: ProviderTokens,
    ) -> Result<(), Self::Error> {
        debug!(user_id = %user_id, provider = %provider.as_str(), "Saving provider tokens");

        // Check if tokens already exist for this user and provider
        let existing = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .one(self.db.as_ref())
            .await?;

        if let Some(existing) = existing {
            if existing.work_connection_id.is_some() {
                return Err(DbErr::Custom("Cannot replace a work sign-in link".into()));
            }
            // Update existing tokens
            let mut model = provider_tokens::ActiveModel::from(existing);
            model.provider_user_id = Set(provider_user_id);
            model.access_token = Set(Some(tokens.access_token.clone()));
            model.refresh_token = Set(tokens.refresh_token.clone());
            model.expires_in = Set(tokens
                .expires_in
                .map(|e| i32::try_from(e).unwrap_or(i32::MAX)));
            model.updated_at = Set(Utc::now().naive_utc());

            model.update(self.db.as_ref()).await?;

            debug!(user_id = %user_id, provider = %provider.as_str(), "Updated provider tokens");
        } else {
            // Insert new tokens
            let model = Self::to_model(user_id, provider, provider_user_id, &tokens);
            model.insert(self.db.as_ref()).await?;

            debug!(user_id = %user_id, provider = %provider.as_str(), "Saved new provider tokens");
        }

        Ok(())
    }

    async fn delete_provider_tokens(
        &self,
        user_id: Uuid,
        provider: &Provider,
    ) -> Result<(), Self::Error> {
        debug!(user_id = %user_id, provider = %provider.as_str(), "Deleting provider tokens");

        let delete_result = ProviderTokensEntity::delete_many()
            .filter(provider_tokens::Column::WorkConnectionId.is_null())
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .exec(self.db.as_ref())
            .await?;

        debug!(
            user_id = %user_id,
            provider = %provider.as_str(),
            deleted_count = delete_result.rows_affected,
            "Deleted provider tokens"
        );

        Ok(())
    }
}
