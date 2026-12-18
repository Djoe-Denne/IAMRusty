//! OAuth use case module for OAuth provider authentication

use async_trait::async_trait;
use iam_domain::entity::oauth_transaction::{
    BeginOAuthTransaction, BegunOAuthTransaction, ConsumeOAuthTransaction,
    ConsumedOAuthTransaction, OAuthTransaction, OAuthTransactionError,
};
use iam_domain::entity::provider::Provider;
use iam_domain::error::DomainError;
use iam_domain::port::repository::{
    oauth_transaction_repository::ProviderSignupError, IdentityRepository, TokenRepository,
    UserEmailRepository, UserRepository,
};
use iam_domain::service::oauth_service::{LinkedOAuthAccount, OAuthService};
use std::sync::Arc;
use thiserror::Error;

/// OAuth use case error
#[derive(Debug, Error)]
pub enum OAuthError {
    /// Domain service error
    #[error("Domain service error: {0}")]
    DomainError(#[from] DomainError),
    #[error("{0}")]
    Transaction(#[from] OAuthTransactionError),
}

/// OAuth use case interface
#[async_trait]
pub trait OAuthUseCase: Send + Sync {
    async fn begin_oauth_transaction(
        &self,
        input: BeginOAuthTransaction,
    ) -> Result<BegunOAuthTransaction, OAuthError>;
    async fn consume_oauth_transaction(
        &self,
        input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError>;

    /// Single route consumer. Legacy-only adapters retain their existing authority.
    async fn consume_login_or_link_transaction(
        &self,
        input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError> {
        self.consume_oauth_transaction(input).await
    }

    /// Dedicated staged-Link consumer; never fall back to legacy after refusal.
    async fn consume_browser_link_transaction(
        &self,
        _input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError> {
        Err(OAuthTransactionError::Storage.into())
    }

    async fn authenticate_browser_link(
        &self,
        _code: &str,
        _consumed: &ConsumedOAuthTransaction,
    ) -> Result<iam_domain::port::browser_session::ProviderAuthentication, OAuthError> {
        Err(OAuthTransactionError::Storage.into())
    }
    async fn verify_work_test(
        &self,
        _consumed: &ConsumedOAuthTransaction,
        _code: &str,
    ) -> Result<(), OAuthError> {
        Err(OAuthTransactionError::Storage.into())
    }

    /// Generate OAuth authorization URL for login flow
    ///
    /// # Errors
    ///
    /// Returns [`OAuthError`] if the authorization URL cannot be generated.
    async fn generate_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, OAuthError>;

    /// Resolve an already-consumed callback without minting credentials.
    async fn prepare_linked_login(
        &self,
        _code: &str,
        _consumed: &ConsumedOAuthTransaction,
    ) -> Result<LinkedOAuthAccount, OAuthError> {
        Err(OAuthTransactionError::Storage.into())
    }

    /// Authenticate a browser Signup without creating business rows or credentials.
    async fn authenticate_browser_signup(
        &self,
        _code: &str,
        _consumed: &ConsumedOAuthTransaction,
    ) -> Result<iam_domain::port::browser_session::ProviderAuthentication, ProviderSignupError>
    {
        Err(ProviderSignupError::Storage)
    }
}

/// OAuth use case implementation - thin orchestration layer
pub struct OAuthUseCaseImpl<UR, TR, UER>
where
    UR: UserRepository,
    TR: TokenRepository,
    UER: UserEmailRepository,
{
    oauth: Arc<OAuthService<UR, TR, UER>>,
    identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
    platform_issuer: String,
    work_catalogue: Option<Arc<super::work_connection::WorkConnectionCatalogue>>,
    oauth_transaction_writer:
        Option<Arc<dyn iam_domain::port::repository::OAuthTransactionWriteRepository>>,
}

impl<UR, TR, UER> OAuthUseCaseImpl<UR, TR, UER>
where
    UR: UserRepository,
    TR: TokenRepository,
    UER: UserEmailRepository,
{
    /// Create a new `OAuthUseCaseImpl`
    pub fn new(
        oauth: Arc<OAuthService<UR, TR, UER>>,
        identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
        platform_issuer: impl Into<String>,
    ) -> Self {
        Self {
            oauth,
            identity_repo,
            platform_issuer: platform_issuer.into(),
            work_catalogue: None,
            oauth_transaction_writer: None,
        }
    }
    #[must_use]
    pub fn with_work_catalogue(
        mut self,
        catalogue: Arc<super::work_connection::WorkConnectionCatalogue>,
    ) -> Self {
        self.work_catalogue = Some(catalogue);
        self
    }

    #[must_use]
    pub fn with_oauth_transaction_writer(
        mut self,
        writer: Arc<dyn iam_domain::port::repository::OAuthTransactionWriteRepository>,
    ) -> Self {
        self.oauth_transaction_writer = Some(writer);
        self
    }
}

#[async_trait]
impl<UR, TR, UER> OAuthUseCase for OAuthUseCaseImpl<UR, TR, UER>
where
    UR: UserRepository + Send + Sync,
    TR: TokenRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    <UR as UserRepository>::Error: std::error::Error + Send + Sync + 'static,
    <TR as TokenRepository>::Error: std::error::Error + Send + Sync + 'static,
    <UER as UserEmailRepository>::Error: std::error::Error + Send + Sync + 'static,
{
    async fn begin_oauth_transaction(
        &self,
        input: BeginOAuthTransaction,
    ) -> Result<BegunOAuthTransaction, OAuthError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(OAuthTransactionError::Storage)?;
        Ok(OAuthTransaction::begin(writer.as_ref(), input).await?)
    }

    async fn consume_oauth_transaction(
        &self,
        input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(OAuthTransactionError::Storage)?;
        Ok(ConsumedOAuthTransaction::consume(writer.as_ref(), input).await?)
    }

    async fn consume_browser_link_transaction(
        &self,
        input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(OAuthTransactionError::Storage)?;
        Ok(ConsumedOAuthTransaction::consume_browser_link(writer.as_ref(), input).await?)
    }

    async fn consume_login_or_link_transaction(
        &self,
        input: ConsumeOAuthTransaction,
    ) -> Result<ConsumedOAuthTransaction, OAuthError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(OAuthTransactionError::Storage)?;
        if matches!(
            input.operation,
            iam_domain::entity::oauth_transaction::OAuthOperation::Link { .. }
        ) && self
            .work_catalogue
            .as_ref()
            .is_some_and(|c| c.directory_provider(&input.provider))
        {
            return Ok(
                ConsumedOAuthTransaction::consume_registered_link(writer.as_ref(), input).await?,
            );
        }
        Ok(ConsumedOAuthTransaction::consume_login_or_link(writer.as_ref(), input).await?)
    }

    async fn authenticate_browser_link(
        &self,
        code: &str,
        consumed: &ConsumedOAuthTransaction,
    ) -> Result<iam_domain::port::browser_session::ProviderAuthentication, OAuthError> {
        self.oauth
            .authenticate_browser_link(consumed, code)
            .await
            .map_err(Into::into)
    }

    async fn verify_work_test(
        &self,
        consumed: &ConsumedOAuthTransaction,
        code: &str,
    ) -> Result<(), OAuthError> {
        if !self
            .work_catalogue
            .as_ref()
            .is_some_and(|c| c.directory_provider(consumed.provider()))
        {
            return Err(OAuthTransactionError::InvalidTransaction.into());
        }
        self.oauth
            .verify_work_test(consumed, code)
            .await
            .map_err(Into::into)
    }

    async fn generate_start_url(
        &self,
        provider: Provider,
        redirect_uri: String,
        state: String,
        begun: &BegunOAuthTransaction,
    ) -> Result<String, OAuthError> {
        self.oauth
            .generate_authorize_url(&provider, &redirect_uri, &state, begun)
            .await
            .map_err(Into::into)
    }

    async fn prepare_linked_login(
        &self,
        code: &str,
        consumed: &ConsumedOAuthTransaction,
    ) -> Result<LinkedOAuthAccount, OAuthError> {
        let account = self
            .oauth
            .process_callback(consumed.provider(), code, consumed.redirect_uri(), consumed)
            .await?;
        let identity = self
            .identity_repo
            .find_by_issuer_subject(&self.platform_issuer, &account.user.id.to_string())
            .await?;
        if !identity.is_some_and(|identity| {
            identity.user_id == account.user.id
                && identity.kind == iam_domain::entity::identity::IdentityKind::Platform
        }) {
            return Err(DomainError::UserNotFound.into());
        }
        Ok(account)
    }

    async fn authenticate_browser_signup(
        &self,
        code: &str,
        consumed: &ConsumedOAuthTransaction,
    ) -> Result<iam_domain::port::browser_session::ProviderAuthentication, ProviderSignupError>
    {
        self.oauth
            .authenticate_signup(consumed, code)
            .await
            .map_err(|error| match error {
                DomainError::RepositoryError(_) | DomainError::ConnectorNotConfigured(_) => {
                    ProviderSignupError::Storage
                }
                _ => ProviderSignupError::Authentication,
            })
    }
}
