//! Link Provider use case module

#[cfg(test)]
mod tests_v2;

use crate::usecase::factory::OAuthProviderFactory;
use async_trait::async_trait;
use iam_domain::entity::oauth_transaction::{
    BegunOAuthTransaction, ConsumedOAuthTransaction, OAuthOperation,
};
use iam_domain::entity::{provider::Provider, user::User, user_email::UserEmail};
use iam_domain::error::DomainError;
use iam_domain::port::service::{
    AuthorizeAuthenticationRequest, FederatedOAuthClient, ProviderAuthentication,
};
use iam_domain::service::ProviderLinkService;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

/// Link provider use case error
#[derive(Debug, Error)]
pub enum LinkProviderError {
    /// Authentication error from authentication provider
    #[error("Authentication error: {0}")]
    AuthError(String),

    /// Domain service error
    #[error("Domain service error: {0}")]
    DomainError(#[from] DomainError),

    /// Provider not configured
    #[error("Provider not configured: {0}")]
    ProviderNotConfigured(String),
}

/// Link provider response
#[derive(Debug)]
pub struct LinkProviderResponse {
    /// Updated user data
    pub user: User,
    /// All user emails (including the new one if added)
    pub emails: Vec<UserEmail>,
    /// Whether a new email was added
    pub new_email_added: bool,
    /// The new email that was added (if any)
    pub new_email: Option<String>,
}

/// Link provider use case interface
#[async_trait]
pub trait LinkProviderUseCase: Send + Sync {
    /// Generate OAuth authorization URL for link provider flow
    ///
    /// # Errors
    ///
    /// Returns [`LinkProviderError`] if the provider is not configured or the URL cannot be generated.
    async fn generate_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, LinkProviderError>;

    /// Generate OAuth authorization URL for relink provider flow
    ///
    /// # Errors
    ///
    /// Returns [`LinkProviderError`] if the provider is not configured or the URL cannot be generated.
    async fn generate_relink_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, LinkProviderError>;

    /// Link a new OAuth provider to an existing authenticated user
    async fn link_provider(
        &self,
        user_id: Uuid,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<LinkProviderResponse, LinkProviderError>;

    /// Relink an existing OAuth provider to replace the existing token
    async fn relink_provider(
        &self,
        user_id: Uuid,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<LinkProviderResponse, LinkProviderError>;
}

/// Link provider use case implementation
pub struct LinkProviderUseCaseImpl<UR, UER, TR>
where
    UR: iam_domain::port::repository::UserRepository + Send + Sync,
    UER: iam_domain::port::repository::UserEmailRepository + Send + Sync,
    TR: iam_domain::port::repository::TokenRepository + Send + Sync,
{
    auth_factory: Arc<OAuthProviderFactory>,
    provider_link_service: Arc<ProviderLinkService<UR, UER, TR>>,
}

impl<UR, UER, TR> LinkProviderUseCaseImpl<UR, UER, TR>
where
    UR: iam_domain::port::repository::UserRepository + Send + Sync,
    UER: iam_domain::port::repository::UserEmailRepository + Send + Sync,
    TR: iam_domain::port::repository::TokenRepository + Send + Sync,
{
    /// Create a new `LinkProviderUseCaseImpl`
    #[must_use]
    pub fn new(
        clients: Arc<HashMap<Provider, Arc<dyn FederatedOAuthClient>>>,
        provider_link_service: Arc<ProviderLinkService<UR, UER, TR>>,
    ) -> Self {
        Self {
            auth_factory: Arc::new(OAuthProviderFactory::new(clients)),
            provider_link_service,
        }
    }

    async fn authorize_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, LinkProviderError> {
        let client = self
            .auth_factory
            .get(&provider)
            .map_err(|_| LinkProviderError::ProviderNotConfigured(provider.as_str().to_string()))?;
        let response = client
            .authorize_authentication(&AuthorizeAuthenticationRequest {
                redirect_uri,
                state,
                nonce: begun.authentication_nonce.clone(),
                code_challenge: begun.code_challenge.clone(),
                code_challenge_method: begun.code_challenge_method.clone(),
            })
            .await
            .map_err(|_| LinkProviderError::AuthError("OAuth authorization failed".into()))?;
        Ok(response.authorization_url)
    }

    /// Complete authorization for tokens and user profile.
    async fn fetch_provider_profile(
        &self,
        provider: &Provider,
        code: String,
        redirect_uri: String,
        consumed: &ConsumedOAuthTransaction,
    ) -> Result<
        (
            iam_domain::entity::provider::ProviderTokens,
            iam_domain::entity::provider::ProviderUserProfile,
        ),
        LinkProviderError,
    > {
        let client = self
            .auth_factory
            .get(provider)
            .map_err(|_| LinkProviderError::ProviderNotConfigured(provider.as_str().to_string()))?;

        if consumed.provider() != provider || consumed.redirect_uri() != redirect_uri {
            return Err(DomainError::InvalidToken.into());
        }
        let ProviderAuthentication { tokens, profile } = consumed
            .complete_authorization(client.as_ref(), &code)
            .await?;

        Ok((tokens, profile))
    }
}

#[async_trait]
impl<UR, UER, TR> LinkProviderUseCase for LinkProviderUseCaseImpl<UR, UER, TR>
where
    UR: iam_domain::port::repository::UserRepository + Send + Sync + 'static,
    UER: iam_domain::port::repository::UserEmailRepository + Send + Sync + 'static,
    TR: iam_domain::port::repository::TokenRepository + Send + Sync + 'static,
    <UR as iam_domain::port::repository::UserRepository>::Error:
        std::error::Error + Send + Sync + 'static,
    <UER as iam_domain::port::repository::UserEmailRepository>::Error:
        std::error::Error + Send + Sync + 'static,
    <TR as iam_domain::port::repository::TokenRepository>::Error:
        std::error::Error + Send + Sync + 'static,
{
    async fn generate_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, LinkProviderError> {
        self.authorize_url(provider, redirect_uri, state, begun)
            .await
    }

    async fn generate_relink_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, LinkProviderError> {
        self.authorize_url(provider, redirect_uri, state, begun)
            .await
    }

    async fn link_provider(
        &self,
        user_id: Uuid,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<LinkProviderResponse, LinkProviderError> {
        if consumed.operation() != &(OAuthOperation::Link { user_id })
            || consumed.browser_flow_hash().is_some()
        {
            // Staged browser Link can only prepare/confirm through its own writer.
            return Err(DomainError::InvalidToken.into());
        }
        let (tokens, profile) = self
            .fetch_provider_profile(&provider, code, redirect_uri, &consumed)
            .await?;

        let result = self
            .provider_link_service
            .link_provider_to_user(user_id, provider, profile.id.clone(), tokens, profile)
            .await?;

        Ok(LinkProviderResponse {
            user: result.user,
            emails: result.emails,
            new_email_added: result.new_email_added,
            new_email: result.new_email,
        })
    }

    async fn relink_provider(
        &self,
        user_id: Uuid,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<LinkProviderResponse, LinkProviderError> {
        if consumed.operation() != &(OAuthOperation::Relink { user_id }) {
            return Err(DomainError::InvalidToken.into());
        }
        let (tokens, profile) = self
            .fetch_provider_profile(&provider, code, redirect_uri, &consumed)
            .await?;

        let result = self
            .provider_link_service
            .relink_provider_for_user(user_id, provider, profile.id.clone(), tokens, profile)
            .await?;

        Ok(LinkProviderResponse {
            user: result.user,
            emails: result.emails,
            new_email_added: result.new_email_added,
            new_email: result.new_email,
        })
    }
}
