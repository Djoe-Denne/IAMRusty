use thiserror::Error;

/// Domain-level errors
#[derive(Debug, Clone, Error)]
pub enum DomainError {
    /// Redacted lifecycle admission outcome (429, or 409 for `EpochConflict`).
    #[error("signing key admission denied: {reason:?}")]
    SigningKeyAdmissionDenied {
        reason: crate::entity::signing_key::SigningKeyAdmissionReason,
        retry_after_seconds: Option<u32>,
    },

    /// New material/binding fails the ratified limits (400, no payload details).
    #[error("invalid signing key material")]
    InvalidSigningKeyMaterial,
    /// User not found
    #[error("User not found")]
    UserNotFound,

    /// Provider not supported
    #[error("Provider not supported: {0}")]
    ProviderNotSupported(String),

    /// `IdP` connector is not configured for this provider slug
    #[error("IdP connector not configured: {0}")]
    ConnectorNotConfigured(String),

    /// Business rule violation
    #[error("Business rule violation: {0}")]
    BusinessRuleViolation(String),

    /// Invalid token
    #[error("Invalid token")]
    InvalidToken,

    /// A locally enrolled authenticator must be verified before session issuance.
    #[error("An authenticator code is required")]
    TotpRequired,

    /// Token expired
    #[error("Token expired")]
    TokenExpired,

    /// Authorization error
    #[error("Authorization error: {0}")]
    AuthorizationError(String),

    /// `OAuth2` error
    #[error("OAuth2 error: {0}")]
    OAuth2Error(String),

    /// User profile error
    #[error("Failed to get user profile: {0}")]
    UserProfileError(String),

    /// No token found for provider and user
    #[error("No token found for provider and user")]
    NoTokenForProvider,

    /// Token generation failed
    #[error("Token generation failed: {0}")]
    TokenGenerationFailed(String),

    /// Token validation failed
    #[error("Token validation failed: {0}")]
    TokenValidationFailed(String),

    /// Token not found
    #[error("Token not found")]
    TokenNotFound,

    /// Repository error
    #[error("Repository error: {0}")]
    RepositoryError(String),

    // Registration-specific errors
    /// Username already taken
    #[error("Username already taken")]
    UsernameTaken,

    /// Invalid username format
    #[error("Invalid username format")]
    InvalidUsername,

    /// Invalid submitted avatar URL.
    #[error("Invalid avatar URL")]
    InvalidAvatarUrl,

    /// User already has username (registration already complete)
    #[error("Registration already completed")]
    RegistrationAlreadyComplete,

    /// Token service error
    #[error("Token service error: {0}")]
    TokenServiceError(String),

    /// Event publishing error
    #[error("Event publishing error: {0}")]
    EventError(String),

    /// External service (`OpenBao` Transit, `WorkloadIdentity`, …)
    #[error("External service error ({service}): {message}")]
    ExternalServiceError { service: String, message: String },
}

impl DomainError {
    /// Build an external-service failure for adapters (`Transit`, `WorkloadIdentity`, …).
    #[must_use]
    pub fn external_service_error(service: &str, message: &str) -> Self {
        Self::ExternalServiceError {
            service: service.to_string(),
            message: message.to_string(),
        }
    }
}
