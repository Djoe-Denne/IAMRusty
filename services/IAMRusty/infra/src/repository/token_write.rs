use async_trait::async_trait;
use iam_domain::entity::provider::{Provider, ProviderTokens};
use iam_domain::port::repository::TokenWriteRepository;
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter};
use std::sync::Arc;
use tracing::debug;
use uuid::Uuid;

use super::entity::{prelude::ProviderTokens as ProviderTokensEntity, provider_tokens};
use super::token_cipher::{apply_sealed_tokens, build_active_model};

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

    /// Convert domain `ProviderTokens` to an encrypted database model
    fn to_model(
        user_id: Uuid,
        provider: &Provider,
        provider_user_id: String,
        tokens: &ProviderTokens,
    ) -> Result<provider_tokens::ActiveModel, DbErr> {
        let expires_in = tokens
            .expires_in
            .map(|e| i32::try_from(e).unwrap_or(i32::MAX));
        build_active_model(user_id, provider, provider_user_id, tokens, expires_in)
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
            let expires_in = tokens
                .expires_in
                .map(|e| i32::try_from(e).unwrap_or(i32::MAX));
            let model = apply_sealed_tokens(existing, provider_user_id, &tokens, expires_in)?;
            model.update(self.db.as_ref()).await?;

            debug!(user_id = %user_id, provider = %provider.as_str(), "Updated provider tokens");
        } else {
            // Insert new tokens (encrypted at rest)
            let model = Self::to_model(user_id, provider, provider_user_id, &tokens)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_model_seals_and_clamps_expiry() {
        let user_id = Uuid::new_v4();
        let provider = Provider::parse_slug("github").expect("github");
        let acc_val = format!("fixture-w-{}", Uuid::new_v4());
        let tokens = ProviderTokens {
            access_token: acc_val,
            refresh_token: None,
            expires_in: Some(u64::MAX),
        };
        let model = TokenWriteRepositoryImpl::to_model(user_id, &provider, "ext-9".into(), &tokens)
            .expect("model");
        assert_eq!(model.expires_in.unwrap(), Some(i32::MAX));
        assert!(model
            .access_token
            .unwrap()
            .as_deref()
            .is_some_and(|s| s.starts_with("enc:v1:")));
    }
}
