use crate::entity::{
    oauth_transaction::{ConsumedOAuthTransaction, OAuthOperation},
    provider::{Provider, ProviderTokens},
    user::User,
};
use crate::error::DomainError;
use crate::port::{
    repository::{TokenRepository, UserEmailRepository, UserRepository},
    service::FederatedOAuthClient,
};
use idp_connect_contract::{AuthorizeAuthenticationRequest, ProviderAuthentication};
use tracing::debug;
use uuid::Uuid;

use std::collections::HashMap;
use std::sync::Arc;

/// Provider authentication matched to an existing account. It confers no session.
pub struct LinkedOAuthAccount {
    pub user: User,
    pub email: Option<String>,
    pub provider_subject: String,
}

/// Authentication service for `OAuth2` providers
pub struct OAuthService<U, T, UE>
where
    U: UserRepository,
    T: TokenRepository,
    UE: UserEmailRepository,
{
    user_repository: U,
    token_repository: T,
    user_email_repository: UE,
    provider_clients: Arc<HashMap<Provider, Arc<dyn FederatedOAuthClient>>>,
}

impl<U, T, UE> OAuthService<U, T, UE>
where
    U: UserRepository,
    T: TokenRepository,
    UE: UserEmailRepository,
{
    /// Create a new auth service
    pub fn new(
        user_repository: U,
        token_repository: T,
        user_email_repository: UE,
        provider_clients: Arc<HashMap<Provider, Arc<dyn FederatedOAuthClient>>>,
    ) -> Self {
        Self {
            user_repository,
            token_repository,
            user_email_repository,
            provider_clients,
        }
    }

    /// Get federated client for the specified provider
    fn get_provider_client(
        &self,
        provider: &Provider,
    ) -> Result<Arc<dyn FederatedOAuthClient>, DomainError> {
        self.provider_clients
            .get(provider)
            .cloned()
            .ok_or_else(|| DomainError::ConnectorNotConfigured(provider.as_str().to_string()))
    }
}

impl<U, T, UE> OAuthService<U, T, UE>
where
    U: UserRepository + Send + Sync,
    T: TokenRepository + Send + Sync,
    UE: UserEmailRepository + Send + Sync,
{
    /// Generate an authorization URL for the provider's `OAuth2` flow.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the provider is unsupported, its client is not configured,
    /// or the federated authorize call fails.
    pub async fn generate_authorize_url(
        &self,
        provider: &Provider,
        redirect_uri: &str,
        state: &str,
        begun: &crate::entity::oauth_transaction::BegunOAuthTransaction,
    ) -> Result<String, DomainError> {
        let client = self.get_provider_client(provider)?;
        let response = client
            .authorize_authentication(&AuthorizeAuthenticationRequest {
                redirect_uri: redirect_uri.to_string(),
                state: state.to_string(),
                nonce: begun.authentication_nonce.clone(),
                code_challenge: begun.code_challenge.clone(),
                code_challenge_method: begun.code_challenge_method.clone(),
            })
            .await
            .map_err(|_| DomainError::OAuth2Error("OAuth authorization failed".into()))?;
        Ok(response.authorization_url)
    }

    /// Resolve the exact linked account without changing any business rows.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the provider is unsupported, authentication completion
    /// fails, the account is not eligible, or the lookup fails.
    pub async fn process_callback(
        &self,
        provider: &Provider,
        code: &str,
        redirect_uri: &str,
        consumed: &crate::entity::oauth_transaction::ConsumedOAuthTransaction,
    ) -> Result<LinkedOAuthAccount, DomainError> {
        if consumed.provider() != provider
            || consumed.redirect_uri() != redirect_uri
            || consumed.operation() != &crate::entity::oauth_transaction::OAuthOperation::Login
        {
            return Err(DomainError::InvalidToken);
        }
        let authentication = self.authenticate(consumed, code).await?;
        let user = self
            .user_repository
            .find_by_provider_user_id(provider, &authentication.profile.id)
            .await
            .map_err(|_| DomainError::RepositoryError("provider identity lookup failed".into()))?
            .filter(User::is_registration_complete)
            .ok_or(DomainError::UserNotFound)?;
        let email = self
            .user_email_repository
            .find_by_user_id(user.id)
            .await
            .map_err(|_| DomainError::RepositoryError("saved address lookup failed".into()))?
            .into_iter()
            .find(|email| email.is_primary)
            .map(|email| email.email);
        Ok(LinkedOAuthAccount {
            user,
            email,
            provider_subject: authentication.profile.id,
        })
    }

    /// Authenticate the consumed Signup intent once.
    ///
    /// # Errors
    ///
    /// Refuses a different intent or an invalid provider completion.
    pub async fn authenticate_signup(
        &self,
        consumed: &ConsumedOAuthTransaction,
        code: &str,
    ) -> Result<ProviderAuthentication, DomainError> {
        if consumed.operation() != &OAuthOperation::Signup {
            return Err(DomainError::InvalidToken);
        }
        self.authenticate(consumed, code).await
    }

    /// Authenticate a staged Link without importing an address or updating a method.
    ///
    /// # Errors
    /// Rejects missing staging, another intent, or provider authentication failure.
    pub async fn authenticate_browser_link(
        &self,
        consumed: &ConsumedOAuthTransaction,
        code: &str,
    ) -> Result<ProviderAuthentication, DomainError> {
        if !matches!(consumed.operation(), OAuthOperation::Link { .. })
            || consumed.browser_flow_hash().is_none()
        {
            return Err(DomainError::InvalidToken);
        }
        self.authenticate(consumed, code).await
    }

    /// Validate the provider exchange and discard all profile and token data.
    ///
    /// # Errors
    /// Refuses other intents, missing browser evidence and failed verification.
    pub async fn verify_work_test(
        &self,
        consumed: &ConsumedOAuthTransaction,
        code: &str,
    ) -> Result<(), DomainError> {
        if !matches!(consumed.operation(), OAuthOperation::Test { .. })
            || consumed.browser_flow_hash().is_none()
        {
            return Err(DomainError::InvalidToken);
        }
        self.authenticate(consumed, code).await.map(drop)
    }

    async fn authenticate(
        &self,
        consumed: &ConsumedOAuthTransaction,
        code: &str,
    ) -> Result<ProviderAuthentication, DomainError> {
        let client = self.get_provider_client(consumed.provider())?;
        let authentication = consumed
            .complete_authorization(client.as_ref(), code)
            .await?;
        if authentication.profile.id.trim().is_empty() {
            return Err(DomainError::UserNotFound);
        }
        Ok(authentication)
    }

    /// Find a user by their ID.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if `user_id` is not a valid UUID, the user does not exist,
    /// or the repository lookup fails.
    pub async fn find_user_by_id(&self, user_id: &str) -> Result<User, DomainError> {
        let uuid = uuid::Uuid::parse_str(user_id).map_err(|_| DomainError::UserNotFound)?;

        let user = self
            .user_repository
            .find_by_id(uuid)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .ok_or(DomainError::UserNotFound)?;

        debug!(user_id = %user.id, "Found user by ID");

        Ok(user)
    }

    /// Get provider tokens for a user.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the user does not exist, no tokens are stored for the
    /// provider, or the repository lookup fails.
    pub async fn get_provider_token(
        &self,
        user_id: Uuid,
        provider: Provider,
    ) -> Result<ProviderTokens, DomainError> {
        // First verify that the user exists (security: don't reveal if user has tokens or not)
        let _user = self
            .user_repository
            .find_by_id(user_id)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .ok_or(DomainError::UserNotFound)?;

        let tokens = self
            .token_repository
            .get_provider_tokens(user_id, &provider)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .ok_or(DomainError::NoTokenForProvider)?;

        debug!(user_id = %user_id, provider = %provider.as_str(), "Retrieved provider token");

        Ok(tokens)
    }

    /// Revoke provider tokens for a user.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the user does not exist, no tokens are stored for the
    /// provider, or the repository operation fails.
    pub async fn revoke_provider_token(
        &self,
        user_id: Uuid,
        provider: Provider,
    ) -> Result<(), DomainError> {
        // First verify that the user exists
        let _user = self
            .user_repository
            .find_by_id(user_id)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?
            .ok_or(DomainError::UserNotFound)?;

        // Check if tokens exist for this user and provider
        let existing_tokens = self
            .token_repository
            .get_provider_tokens(user_id, &provider)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?;

        if existing_tokens.is_none() {
            return Err(DomainError::NoTokenForProvider);
        }

        // Delete the tokens
        self.token_repository
            .delete_provider_tokens(user_id, &provider)
            .await
            .map_err(|e| DomainError::RepositoryError(e.to_string()))?;

        debug!(user_id = %user_id, provider = %provider.as_str(), "Revoked provider token");

        Ok(())
    }
}

#[cfg(test)]
mod missing_client_tests {
    mod tests_v2;

    use super::*;
    use crate::entity::provider_link::ProviderLink;
    use crate::entity::user_email::UserEmail;
    use crate::port::repository::{
        TokenReadRepository, TokenWriteRepository, UserEmailReadRepository,
        UserEmailWriteRepository, UserReadRepository, UserWriteRepository,
    };

    #[derive(Debug)]
    struct StubError;

    impl std::fmt::Display for StubError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "stub")
        }
    }

    impl std::error::Error for StubError {}

    struct StubUser;
    struct StubTokens;
    struct StubEmails;

    #[async_trait::async_trait]
    impl UserReadRepository for StubUser {
        type Error = StubError;
        async fn find_by_id(&self, _: Uuid) -> Result<Option<User>, Self::Error> {
            Err(StubError)
        }
        async fn github_linked(&self, _: Uuid) -> Result<bool, Self::Error> {
            Err(StubError)
        }
        async fn find_by_email(&self, _: &str) -> Result<Option<User>, Self::Error> {
            Err(StubError)
        }
        async fn find_by_username(&self, _: &str) -> Result<Option<User>, Self::Error> {
            Err(StubError)
        }
        async fn find_by_provider_user_id(
            &self,
            _: &Provider,
            _: &str,
        ) -> Result<Option<User>, Self::Error> {
            Err(StubError)
        }
    }

    #[async_trait::async_trait]
    impl UserWriteRepository for StubUser {
        type Error = StubError;
        async fn create(&self, _: User) -> Result<User, Self::Error> {
            Err(StubError)
        }
        async fn update(&self, _: User) -> Result<User, Self::Error> {
            Err(StubError)
        }
    }

    #[async_trait::async_trait]
    impl TokenReadRepository for StubTokens {
        type Error = StubError;
        async fn get_provider_tokens(
            &self,
            _: Uuid,
            _: &Provider,
        ) -> Result<Option<ProviderTokens>, Self::Error> {
            Err(StubError)
        }
        async fn get_provider_link(
            &self,
            _: Uuid,
            _: &Provider,
        ) -> Result<Option<ProviderLink>, Self::Error> {
            Err(StubError)
        }
        async fn get_user_provider_links(&self, _: Uuid) -> Result<Vec<ProviderLink>, Self::Error> {
            Err(StubError)
        }
    }

    #[async_trait::async_trait]
    impl TokenWriteRepository for StubTokens {
        type Error = StubError;
        async fn save_provider_tokens(
            &self,
            _: Uuid,
            _: &Provider,
            _: String,
            _: ProviderTokens,
        ) -> Result<(), Self::Error> {
            Err(StubError)
        }
        async fn delete_provider_tokens(&self, _: Uuid, _: &Provider) -> Result<(), Self::Error> {
            Err(StubError)
        }
    }

    #[async_trait::async_trait]
    impl UserEmailReadRepository for StubEmails {
        type Error = StubError;
        async fn find_by_user_id(&self, _: Uuid) -> Result<Vec<UserEmail>, Self::Error> {
            Err(StubError)
        }
        async fn find_by_id(&self, _: Uuid) -> Result<Option<UserEmail>, Self::Error> {
            Err(StubError)
        }
        async fn find_by_email(&self, _: &str) -> Result<Option<UserEmail>, Self::Error> {
            Err(StubError)
        }
        async fn find_primary_by_user_id(&self, _: Uuid) -> Result<Option<UserEmail>, Self::Error> {
            Err(StubError)
        }
    }

    #[async_trait::async_trait]
    impl UserEmailWriteRepository for StubEmails {
        type Error = StubError;
        async fn create(&self, _: UserEmail) -> Result<UserEmail, Self::Error> {
            Err(StubError)
        }
        async fn update(&self, _: UserEmail) -> Result<UserEmail, Self::Error> {
            Err(StubError)
        }
        async fn delete(&self, _: Uuid) -> Result<(), Self::Error> {
            Err(StubError)
        }
        async fn set_as_primary(&self, _: Uuid, _: Uuid) -> Result<(), Self::Error> {
            Err(StubError)
        }
    }

    #[tokio::test]
    async fn empty_client_map_returns_connector_not_configured() {
        let service = OAuthService::new(StubUser, StubTokens, StubEmails, Arc::new(HashMap::new()));
        let provider = Provider::parse_slug("github").expect("github slug");
        let err = service
            .generate_authorize_url(
                &provider,
                "http://localhost/cb",
                "state",
                &crate::entity::oauth_transaction::BegunOAuthTransaction {
                    code_challenge: None,
                    code_challenge_method: None,
                    authentication_nonce: String::new(),
                },
            )
            .await
            .expect_err("empty catalogue");
        assert!(
            matches!(err, DomainError::ConnectorNotConfigured(ref slug) if slug == "github"),
            "unexpected error: {err:?}"
        );
    }
}
