//! `IAMRusty` event adapter implementation using rustycog-events generic adapter system
//!
//! This module provides IAMRusty-specific implementations of the `EventAdapter` and `ErrorMapper`
//! traits from rustycog-events, allowing seamless integration while maintaining architectural
//! separation.

use std::{collections::HashMap, fmt, sync::Arc};

use async_trait::async_trait;
use iam_domain::{
    entity::events::{PASSWORD_RESET_REQUESTED, PROFILE_EMAIL_VERIFICATION_REQUESTED},
    error::DomainError,
};
use rustycog::config::QueueConfig;
use rustycog::core::error::ServiceError;
use rustycog::events::{
    adapter::ErrorMapper,
    create_event_publisher_from_queue_config,
    event::{DomainEvent, EventPublisher},
    ConcreteEventPublisher,
};
use uuid::Uuid;

/// Stored envelopes and recipient metadata must stay out of diagnostic formatting.
pub struct IamOutboxPublisher {
    inner: Arc<dyn EventPublisher<DomainError>>,
    available: bool,
}

impl IamOutboxPublisher {
    #[must_use]
    pub const fn new(inner: Arc<dyn EventPublisher<DomainError>>, available: bool) -> Self {
        Self { inner, available }
    }

    fn private(event: &dyn DomainEvent) -> bool {
        matches!(
            event.event_type(),
            "user_signed_up" | PASSWORD_RESET_REQUESTED | PROFILE_EMAIL_VERIFICATION_REQUESTED
        )
    }
}

#[async_trait]
impl EventPublisher<DomainError> for IamOutboxPublisher {
    async fn publish(&self, event: &dyn DomainEvent) -> Result<(), DomainError> {
        if Self::private(event) {
            if !self.available || event.version() != 2 {
                return Err(DomainError::RepositoryError(
                    "Email transport unavailable".into(),
                ));
            }
            self.inner.publish(&PrivateDeliveryEvent(event)).await
        } else {
            self.inner.publish(event).await
        }
    }

    async fn publish_batch(&self, events: &[Box<dyn DomainEvent>]) -> Result<(), DomainError> {
        if !events.iter().any(|event| Self::private(event.as_ref())) {
            return self.inner.publish_batch(events).await;
        }
        for event in events {
            self.publish(event.as_ref()).await?;
        }
        Ok(())
    }

    async fn health_check(&self) -> Result<(), DomainError> {
        self.inner.health_check().await
    }
}

/// A borrowed view that changes only diagnostic formatting, never transport.
struct PrivateDeliveryEvent<'a>(&'a dyn DomainEvent);

impl fmt::Debug for PrivateDeliveryEvent<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrivateDeliveryEvent")
            .field("event_type", &self.0.event_type())
            .field("event_id", &self.0.event_id())
            .finish_non_exhaustive()
    }
}

impl DomainEvent for PrivateDeliveryEvent<'_> {
    fn event_type(&self) -> &str {
        self.0.event_type()
    }

    fn event_id(&self) -> Uuid {
        self.0.event_id()
    }

    fn aggregate_id(&self) -> Uuid {
        self.0.aggregate_id()
    }

    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.0.occurred_at()
    }

    fn version(&self) -> u32 {
        self.0.version()
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        self.0.to_json()
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.0.metadata()
    }
}

/// IAMRusty-specific error mapper implementation
pub struct IAMErrorMapper;

impl ErrorMapper<DomainError> for IAMErrorMapper {
    fn to_service_error(&self, error: DomainError) -> ServiceError {
        match error {
            DomainError::UserNotFound => ServiceError::not_found("User not found"),
            DomainError::ProviderNotSupported(provider) => {
                ServiceError::validation(format!("Provider not supported: {provider}"))
            }
            DomainError::ConnectorNotConfigured(provider) => {
                ServiceError::validation(format!("IdP connector not configured: {provider}"))
            }
            DomainError::BusinessRuleViolation(message) => ServiceError::business(message),
            DomainError::InvalidToken => ServiceError::authentication("Invalid token"),
            DomainError::TokenExpired => ServiceError::authentication("Token expired"),
            DomainError::TotpRequired => {
                ServiceError::authentication("Authenticator code required")
            }
            DomainError::AuthorizationError(message) => ServiceError::authorization(message),
            DomainError::OAuth2Error(message) => {
                ServiceError::infrastructure(format!("OAuth2 error: {message}"))
            }
            DomainError::UserProfileError(message) => {
                ServiceError::infrastructure(format!("User profile error: {message}"))
            }
            DomainError::NoTokenForProvider => {
                ServiceError::not_found("No token found for provider and user".to_string())
            }
            DomainError::TokenGenerationFailed(message) => {
                ServiceError::internal(format!("Token generation failed: {message}"))
            }
            DomainError::TokenValidationFailed(message) => {
                ServiceError::validation(format!("Token validation failed: {message}"))
            }
            DomainError::RepositoryError(message) => {
                ServiceError::infrastructure(format!("Repository error: {message}"))
            }
            // Registration-specific errors
            DomainError::UsernameTaken => {
                ServiceError::business("Username already taken".to_string())
            }
            DomainError::InvalidUsername => {
                ServiceError::validation("Invalid username format".to_string())
            }
            DomainError::InvalidAvatarUrl => ServiceError::validation("Invalid avatar URL"),
            DomainError::RegistrationAlreadyComplete => {
                ServiceError::business("Registration already completed".to_string())
            }
            DomainError::TokenServiceError(message) => {
                ServiceError::infrastructure(format!("Token service error: {message}"))
            }
            DomainError::EventError(message) => {
                ServiceError::infrastructure(format!("Event error: {message}"))
            }
            DomainError::ExternalServiceError { service, message } => {
                ServiceError::infrastructure(format!("{service}: {message}"))
            }
            DomainError::TokenNotFound => ServiceError::authentication("Token not found"),
            DomainError::SigningKeyAdmissionDenied { .. } => {
                ServiceError::authorization("Signing key admission denied")
            }
            DomainError::InvalidSigningKeyMaterial => {
                ServiceError::validation("Invalid signing key material")
            }
        }
    }

    fn from_service_error(&self, error: ServiceError) -> DomainError {
        match error {
            ServiceError::Authentication { message, .. } => {
                DomainError::AuthorizationError(message)
            }
            ServiceError::Authorization { message, .. } => DomainError::AuthorizationError(message),
            ServiceError::NotFound { .. } => DomainError::UserNotFound,
            ServiceError::Infrastructure { message, .. } => DomainError::RepositoryError(message),
            ServiceError::Validation { message, .. } => DomainError::TokenValidationFailed(message),
            ServiceError::Business { message, .. } => DomainError::BusinessRuleViolation(message),
            ServiceError::Timeout { message, .. } => {
                DomainError::RepositoryError(format!("Timeout: {message}"))
            }
            ServiceError::ServiceUnavailable { message, .. } => {
                DomainError::RepositoryError(format!("Service unavailable: {message}"))
            }
            ServiceError::Internal { message, .. } => {
                DomainError::RepositoryError(format!("Internal error: {message}"))
            }
            ServiceError::Conflict { message, .. } => {
                DomainError::RepositoryError(format!("Conflict: {message}"))
            }
            ServiceError::RateLimit { message, .. } => {
                DomainError::RepositoryError(format!("Rate limit: {message}"))
            }
        }
    }
}

/// Factory function to create an event publisher with queue config for `IAMRusty` domain layer
///
/// # Errors
///
/// Returns [`DomainError`] when the queue publisher cannot be created from `config`.
pub async fn create_event_publisher_with_queue_config(
    config: &QueueConfig,
) -> Result<Arc<ConcreteEventPublisher>, DomainError> {
    let publisher = create_event_publisher_from_queue_config(config)
        .await
        .map_err(|service_error| IAMErrorMapper.from_service_error(service_error))?;
    readiness::signal_queue_status(
        "iam",
        readiness::QueueRole::Publisher,
        &readiness::classify_publisher(config, publisher.as_ref()),
    );
    Ok(publisher)
}
