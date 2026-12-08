//! OAuth use case module for OAuth provider authentication

use async_trait::async_trait;
use iam_domain::entity::oauth_transaction::{
    BeginOAuthTransaction, BegunOAuthTransaction, ConsumeOAuthTransaction,
    ConsumedOAuthTransaction, OAuthTransaction, OAuthTransactionError,
};
use iam_domain::entity::{provider::Provider, user::User};
use iam_domain::error::DomainError;
use iam_domain::port::{
    repository::{
        oauth_transaction_repository::ProviderSignupError, IdentityRepository, TokenRepository,
        UserEmailRepository, UserRepository,
    },
    service::AuthTokenService,
};
use iam_domain::service::oauth_service::{LinkedOAuthAccount, OAuthService};
use serde::{Deserialize, Serialize};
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

/// OAuth login response for complete users
#[derive(Serialize, Deserialize)]
pub struct OAuthResponse {
    /// User data
    pub user: User,
    /// User's primary email
    pub email: Option<String>,
    /// JWT access token (our internal token for user authentication)
    pub access_token: String,
    /// Access token expiration time in seconds
    pub expires_in: u64,
    /// Refresh token for getting new access tokens
    pub refresh_token: String,
}

impl std::fmt::Debug for OAuthResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuthResponse([redacted])")
    }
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

    /// Exchange once and issue a session for a complete, exactly linked account.
    async fn oauth_login(
        &self,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<OAuthResponse, OAuthError>;

    /// Resolve an already-consumed callback without minting credentials.
    async fn prepare_linked_login(
        &self,
        _code: &str,
        _consumed: &ConsumedOAuthTransaction,
    ) -> Result<LinkedOAuthAccount, OAuthError> {
        Err(OAuthTransactionError::Storage.into())
    }

    async fn prepare_signup(
        &self,
        _code: String,
        _consumed: ConsumedOAuthTransaction,
    ) -> Result<String, ProviderSignupError> {
        Err(ProviderSignupError::Storage)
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

    async fn confirm_signup(
        &self,
        _handle: String,
        _username: String,
        _browser_hash: [u8; 32],
    ) -> Result<OAuthResponse, ProviderSignupError> {
        Err(ProviderSignupError::Storage)
    }
}

/// OAuth use case implementation - thin orchestration layer
pub struct OAuthUseCaseImpl<UR, TR, UER, TS>
where
    UR: UserRepository,
    TR: TokenRepository,
    UER: UserEmailRepository,
    TS: AuthTokenService,
{
    oauth: Arc<OAuthService<UR, TR, UER>>,
    token: Arc<TS>,
    identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
    platform_issuer: String,
    session_writer: Option<Arc<dyn iam_domain::port::repository::AuthenticationSessionWriter>>,
    oauth_transaction_writer:
        Option<Arc<dyn iam_domain::port::repository::OAuthTransactionWriteRepository>>,
}

impl<UR, TR, UER, TS> OAuthUseCaseImpl<UR, TR, UER, TS>
where
    UR: UserRepository,
    TR: TokenRepository,
    UER: UserEmailRepository,
    TS: AuthTokenService,
{
    /// Create a new `OAuthUseCaseImpl`
    pub fn new(
        oauth: Arc<OAuthService<UR, TR, UER>>,
        token: Arc<TS>,
        identity_repo: Arc<dyn IdentityRepository<Error = DomainError>>,
        platform_issuer: impl Into<String>,
    ) -> Self {
        Self {
            oauth,
            token,
            identity_repo,
            platform_issuer: platform_issuer.into(),
            session_writer: None,
            oauth_transaction_writer: None,
        }
    }
    #[must_use]
    pub fn with_session_writer(
        mut self,
        writer: Arc<dyn iam_domain::port::repository::AuthenticationSessionWriter>,
    ) -> Self {
        self.session_writer = Some(writer);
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
impl<UR, TR, UER, TS> OAuthUseCase for OAuthUseCaseImpl<UR, TR, UER, TS>
where
    UR: UserRepository + Send + Sync,
    TR: TokenRepository + Send + Sync,
    UER: UserEmailRepository + Send + Sync,
    TS: AuthTokenService + Send + Sync,
    <UR as UserRepository>::Error: std::error::Error + Send + Sync + 'static,
    <TR as TokenRepository>::Error: std::error::Error + Send + Sync + 'static,
    <UER as UserEmailRepository>::Error: std::error::Error + Send + Sync + 'static,
    TS::Error: std::error::Error + Send + Sync + 'static,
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

    async fn oauth_login(
        &self,
        provider: Provider,
        code: String,
        redirect_uri: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<OAuthResponse, OAuthError> {
        if consumed.browser_flow_hash().is_some()
            || consumed.provider() != &provider
            || consumed.redirect_uri() != redirect_uri
        {
            return Err(OAuthTransactionError::InvalidTransaction.into());
        }
        let LinkedOAuthAccount { user, email, .. } =
            self.prepare_linked_login(&code, &consumed).await?;

        // User is complete - generate proper access and refresh tokens
        let access_token = self
            .token
            .generate_access_token(user.id, user.auth_epoch)
            .await
            .map_err(|e| OAuthError::DomainError(DomainError::TokenServiceError(e.to_string())))?;

        let refresh_token = self
            .token
            .generate_refresh_token(user.id, user.auth_epoch)
            .await
            .map_err(|e| OAuthError::DomainError(DomainError::TokenServiceError(e.to_string())))?;

        // Calculate expires_in from the actual token expiration
        let now = chrono::Utc::now();
        let expires_in =
            u64::try_from((access_token.expires_at - now).num_seconds().max(0)).unwrap_or(0);

        self.session_writer
            .as_ref()
            .ok_or_else(|| DomainError::RepositoryError("session writer not configured".into()))?
            .issue(refresh_token.clone(), user.password_hash.clone())
            .await?;

        Ok(OAuthResponse {
            user,
            email,
            access_token: access_token.token,
            expires_in,
            refresh_token: refresh_token.token,
        })
    }

    async fn prepare_signup(
        &self,
        code: String,
        consumed: ConsumedOAuthTransaction,
    ) -> Result<String, ProviderSignupError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(ProviderSignupError::Storage)?;
        let authentication = self
            .oauth
            .authenticate_signup(&consumed, &code)
            .await
            .map_err(|_| ProviderSignupError::Authentication)?;
        writer.prepare_signup(&consumed, authentication).await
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

    async fn confirm_signup(
        &self,
        handle: String,
        username: String,
        browser_hash: [u8; 32],
    ) -> Result<OAuthResponse, ProviderSignupError> {
        let writer = self
            .oauth_transaction_writer
            .as_ref()
            .ok_or(ProviderSignupError::Storage)?;
        writer
            .check_signup_preparation(&handle, browser_hash)
            .await?;
        iam_domain::service::registration_service::UsernameValidator::validate(&username)
            .map_err(|_| ProviderSignupError::InvalidUsername)?;
        let user_id = uuid::Uuid::new_v4();
        let access = self
            .token
            .generate_access_token(user_id, 0)
            .await
            .map_err(|_| ProviderSignupError::Storage)?;
        let refresh = self
            .token
            .generate_refresh_token(user_id, 0)
            .await
            .map_err(|_| ProviderSignupError::Storage)?;
        let (user, email) = writer
            .confirm_signup(
                &handle,
                browser_hash,
                username,
                &refresh,
                &self.platform_issuer,
            )
            .await?;
        Ok(OAuthResponse {
            user,
            email: Some(email),
            access_token: access.token,
            expires_in: u64::try_from(
                (access.expires_at - chrono::Utc::now())
                    .num_seconds()
                    .max(0),
            )
            .unwrap_or(0),
            refresh_token: refresh.token,
        })
    }
}
