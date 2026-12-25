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
use super::token_cipher::seal_token_pair;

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
        let (sealed_access, sealed_refresh) = seal_token_pair(
            user_id,
            provider.as_str(),
            &tokens.access_token,
            tokens.refresh_token.as_deref(),
        )?;
        Ok(provider_tokens::ActiveModel {
            id: ActiveValue::default(), // Auto-generated
            user_id: Set(user_id),
            provider: Set(provider.as_str().to_string()),
            provider_user_id: Set(provider_user_id),
            access_token: Set(Some(sealed_access)),
            work_connection_id: Set(None),
            refresh_token: Set(sealed_refresh),
            expires_in: Set(tokens
                .expires_in
                .map(|e| i32::try_from(e).unwrap_or(i32::MAX))),
            created_at: Set(Utc::now().naive_utc()),
            updated_at: Set(Utc::now().naive_utc()),
        })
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
            // Update existing tokens (encrypted at rest)
            let (sealed_access, sealed_refresh) = seal_token_pair(
                user_id,
                provider.as_str(),
                &tokens.access_token,
                tokens.refresh_token.as_deref(),
            )?;
            let mut model = provider_tokens::ActiveModel::from(existing);
            model.provider_user_id = Set(provider_user_id);
            model.access_token = Set(Some(sealed_access));
            model.refresh_token = Set(sealed_refresh);
            model.expires_in = Set(tokens
                .expires_in
                .map(|e| i32::try_from(e).unwrap_or(i32::MAX)));
            model.updated_at = Set(Utc::now().naive_utc());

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
    fn to_model_seals_access_and_refresh_tokens() {
        let user_id = Uuid::new_v4();
        let provider = Provider::parse_slug("github").expect("github");
        let acc_val = format!("fixture-a-{}", Uuid::new_v4());
        let ref_val = format!("fixture-r-{}", Uuid::new_v4());
        let tokens = ProviderTokens {
            access_token: acc_val.clone(),
            refresh_token: Some(ref_val.clone()),
            expires_in: Some(900),
        };
        let model = TokenWriteRepositoryImpl::to_model(user_id, &provider, "ext-9".into(), &tokens)
            .expect("model");
        let acc = model.access_token.unwrap().expect("access");
        let refresh = model.refresh_token.unwrap().expect("refresh");
        assert!(acc.starts_with("enc:v1:"));
        assert!(refresh.starts_with("enc:v1:"));
        let opened = crate::repository::token_cipher::open_token_pair(
            user_id,
            "github",
            Some(&acc),
            Some(&refresh),
        )
        .expect("open")
        .expect("some");
        assert_eq!(opened, (acc_val, Some(ref_val)));
    }
}
