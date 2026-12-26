use async_trait::async_trait;
use iam_domain::entity::provider::{Provider, ProviderTokens};
use iam_domain::entity::provider_link::ProviderLink;
use iam_domain::port::repository::{TokenReadRepository, TokenWriteRepository};
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter};
use tracing::debug;
use uuid::Uuid;

use super::entity::{prelude::ProviderTokens as ProviderTokensEntity, provider_tokens};
use super::token_cipher::{apply_sealed_tokens, build_active_model, model_to_domain};

/// `SeaORM` implementation of `TokenRepository`
pub struct TokenRepositoryImpl {
    db: DatabaseConnection,
}

impl TokenRepositoryImpl {
    /// Create a new `TokenRepositoryImpl`
    #[must_use]
    pub const fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Convert domain `ProviderTokens` to an encrypted database model
    fn to_model(
        user_id: Uuid,
        provider: &Provider,
        provider_user_id: String,
        tokens: &ProviderTokens,
    ) -> Result<provider_tokens::ActiveModel, DbErr> {
        let expires_in = tokens.expires_in.and_then(|e| i32::try_from(e).ok());
        build_active_model(user_id, provider, provider_user_id, tokens, expires_in)
    }

    /// Convert a database model to domain `ProviderTokens`, decrypting sealed tokens.
    fn to_domain(model: &provider_tokens::Model) -> Result<Option<ProviderTokens>, DbErr> {
        model_to_domain(model)
    }
}

#[async_trait]
impl TokenReadRepository for TokenRepositoryImpl {
    type Error = DbErr;

    async fn provider_tokens(
        &self,
        user_id: Uuid,
        provider: &Provider,
    ) -> Result<Option<ProviderTokens>, Self::Error> {
        let tokens = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .one(&self.db)
            .await?;

        tokens
            .as_ref()
            .map(Self::to_domain)
            .transpose()
            .map(Option::flatten)
    }

    async fn provider_link(
        &self,
        user_id: Uuid,
        provider: &Provider,
    ) -> Result<Option<ProviderLink>, Self::Error> {
        let token = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .one(&self.db)
            .await?;

        Ok(token
            .map(super::provider_link_map::to_provider_link)
            .transpose()?)
    }

    async fn user_provider_links(&self, user_id: Uuid) -> Result<Vec<ProviderLink>, Self::Error> {
        let tokens = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .all(&self.db)
            .await?;

        tokens
            .into_iter()
            .map(super::provider_link_map::to_provider_link)
            .collect::<Result<Vec<_>, _>>()
    }
}

#[async_trait]
impl TokenWriteRepository for TokenRepositoryImpl {
    type Error = DbErr;

    async fn save_provider_tokens(
        &self,
        user_id: Uuid,
        provider: &Provider,
        provider_user_id: String,
        tokens: ProviderTokens,
    ) -> Result<(), Self::Error> {
        // Check if tokens already exist for this user and provider
        let existing = ProviderTokensEntity::find()
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .one(&self.db)
            .await?;

        if let Some(existing) = existing {
            if existing.work_connection_id.is_some() {
                return Err(DbErr::Custom("Cannot replace a work sign-in link".into()));
            }
            let expires_in = tokens.expires_in.and_then(|e| i32::try_from(e).ok());
            let model = apply_sealed_tokens(existing, provider_user_id, &tokens, expires_in)?;
            model.update(&self.db).await?;

            debug!(user_id = %user_id, provider = %provider.as_str(), "Updated provider tokens");
        } else {
            // Insert new tokens (encrypted at rest)
            let model = Self::to_model(user_id, provider, provider_user_id, &tokens)?;
            model.insert(&self.db).await?;

            debug!(user_id = %user_id, provider = %provider.as_str(), "Saved new provider tokens");
        }

        Ok(())
    }

    async fn delete_provider_tokens(
        &self,
        user_id: Uuid,
        provider: &Provider,
    ) -> Result<(), Self::Error> {
        let result = ProviderTokensEntity::delete_many()
            .filter(provider_tokens::Column::WorkConnectionId.is_null())
            .filter(provider_tokens::Column::UserId.eq(user_id))
            .filter(provider_tokens::Column::Provider.eq(provider.as_str()))
            .exec(&self.db)
            .await?;

        debug!(
            user_id = %user_id,
            provider = %provider.as_str(),
            rows_affected = result.rows_affected,
            "Deleted provider tokens"
        );

        Ok(())
    }
}

#[cfg(test)]
mod provider_link_mapping_tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn model(provider: &str) -> provider_tokens::Model {
        provider_tokens::Model {
            id: 1,
            user_id: Uuid::nil(),
            provider: provider.to_string(),
            access_token: Some("tok".to_string()),
            work_connection_id: None,
            refresh_token: None,
            expires_in: None,
            created_at: NaiveDateTime::default(),
            updated_at: NaiveDateTime::default(),
            provider_user_id: "u1".to_string(),
        }
    }

    #[test]
    fn gitlab_row_is_not_github() {
        let link = crate::repository::provider_link_map::to_provider_link(model("gitlab"))
            .expect("gitlab slug");
        assert_eq!(link.provider.as_str(), "gitlab");
        let github = Provider::parse_slug("github").expect("github");
        assert_ne!(link.provider, github);
    }

    #[test]
    fn bitbucket_row_is_not_github() {
        let link = crate::repository::provider_link_map::to_provider_link(model("bitbucket"))
            .expect("bitbucket slug");
        assert_eq!(link.provider.as_str(), "bitbucket");
        let github = Provider::parse_slug("github").expect("github");
        assert_ne!(link.provider, github);
    }

    #[test]
    fn illegal_row_is_mapping_error() {
        let err = crate::repository::provider_link_map::to_provider_link(model("not-github"))
            .expect_err("illegal slug");
        assert!(err.to_string().contains("invalid provider slug"));
    }

    #[test]
    fn to_model_and_to_domain_delegate_to_sealed_cipher() {
        let user_id = Uuid::new_v4();
        let provider = Provider::parse_slug("github").expect("github");
        let acc_val = format!("fixture-a-{}", Uuid::new_v4());
        let ref_val = format!("fixture-r-{}", Uuid::new_v4());
        let tokens = ProviderTokens {
            access_token: acc_val.clone(),
            refresh_token: Some(ref_val.clone()),
            expires_in: Some(3600),
        };
        let active =
            TokenRepositoryImpl::to_model(user_id, &provider, "ext-1".into(), &tokens).expect("m");
        let mut row = model("github");
        row.user_id = user_id;
        row.access_token = active.access_token.unwrap();
        row.refresh_token = active.refresh_token.unwrap();
        let domain = TokenRepositoryImpl::to_domain(&row)
            .expect("open")
            .expect("some");
        assert_eq!(domain.access_token, acc_val);
        assert_eq!(domain.refresh_token.as_deref(), Some(ref_val.as_str()));
    }
}
