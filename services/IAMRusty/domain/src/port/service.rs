use crate::entity::{
    registration_token::RegistrationTokenClaims,
    token::{JwkSet, JwtToken, RefreshToken, TokenClaims},
};
use crate::error::DomainError;
use async_trait::async_trait;
use uuid::Uuid;

pub use idp_connect_contract::{
    AuthorizeAuthenticationRequest, AuthorizeResponse, CompleteAuthorizationRequest,
    FederatedOAuthClient, FederatedOAuthError, ProviderAuthentication,
};

/// JWT token encoder/decoder
///
/// `encode` is async so RS256 can call [`crate::port::SigningProvider::sign_digest`]
/// (PEM local or `OpenBao` Transit) on the login/refresh path only.
#[async_trait]
pub trait JwtTokenEncoder: Send + Sync {
    /// Encode a token with the given claims.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if encoding or signing the token fails.
    async fn encode(&self, claims: &TokenClaims) -> Result<String, DomainError>;

    /// Decode a token and validate its signature.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the token is invalid, expired, or signature verification fails.
    fn decode(&self, token: &str) -> Result<TokenClaims, DomainError>;

    /// Get the JSON Web Key Set (JWKS) for token verification
    fn jwks(&self) -> JwkSet;
}

/// Registration token service for managing RSA-signed registration tokens
#[async_trait]
pub trait RegistrationTokenService: Send + Sync {
    /// Generate a registration token for email/password flow.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the token cannot be signed.
    async fn generate_registration_token(
        &self,
        user_id: Uuid,
        email: String,
        auth_epoch: u64,
    ) -> Result<String, DomainError>;

    /// Generate a registration token for OAuth flow.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the token cannot be signed.
    async fn generate_oauth_registration_token(
        &self,
        user_id: Uuid,
        email: String,
        provider_info: crate::entity::registration_token::ProviderInfo,
    ) -> Result<String, DomainError>;

    /// Validate and decode a registration token.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the token is invalid, expired, or cannot be decoded.
    async fn validate_registration_token(
        &self,
        token: &str,
    ) -> Result<RegistrationTokenClaims, DomainError>;

    /// Check if a registration token is valid and not expired
    async fn is_registration_token_valid(&self, token: &str) -> bool;
}

/// Token service for handling JWT tokens
#[async_trait]
pub trait AuthTokenService: Send + Sync {
    /// Error type returned by this service
    type Error: std::error::Error + Send + Sync + 'static;

    /// Generate an access token for a user
    async fn generate_access_token(
        &self,
        user_id: Uuid,
        auth_epoch: u64,
    ) -> Result<JwtToken, Self::Error>;

    /// Generate a refresh token for a user
    async fn generate_refresh_token(
        &self,
        user_id: Uuid,
        auth_epoch: u64,
    ) -> Result<RefreshToken, Self::Error>;

    /// Validate an access token and extract the user ID
    async fn validate_access_token(&self, token: &str) -> Result<Uuid, Self::Error>;

    /// Validate a refresh token
    async fn validate_refresh_token(&self, token: &str) -> Result<RefreshToken, Self::Error>;
}
