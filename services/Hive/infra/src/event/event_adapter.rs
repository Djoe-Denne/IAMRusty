//! Hive event adapter implementation using rustycog-events generic adapter system
//!
//! This module provides Hive-specific implementations of the `EventAdapter` and `ErrorMapper`
//! traits from rustycog-events, allowing seamless integration while maintaining architectural
//! separation.

use readiness::{
    classify_publisher, create_signaled_multi_queue_event_publisher, signal_queue_status, QueueRole,
};
use rustycog::config::QueueConfig;
use rustycog::core::error::DomainError;
use rustycog::core::error::ServiceError;
use rustycog::events::{
    adapter::{ErrorMapper, MultiQueueEventPublisher},
    create_event_publisher_from_queue_config, ConcreteEventPublisher, DomainEvent, EventPublisher,
};
use std::collections::HashSet;
use std::hash::BuildHasher;
use std::sync::Arc;

/// Hive-specific error mapper implementation
pub struct HiveErrorMapper;

/// Prevent a disabled transport or a missing private route from acknowledging
/// an invitation already committed by an earlier application instance.
pub struct HiveOutboxPublisher {
    inner: Arc<dyn EventPublisher<DomainError>>,
    invitation_route_live: bool,
}

impl HiveOutboxPublisher {
    #[must_use]
    pub const fn new(
        inner: Arc<dyn EventPublisher<DomainError>>,
        invitation_route_live: bool,
    ) -> Self {
        Self {
            inner,
            invitation_route_live,
        }
    }

    fn check(&self, event: &dyn DomainEvent) -> Result<(), DomainError> {
        if event.event_type() == "invitation_created"
            && (!self.invitation_route_live || event.version() != 2)
        {
            return Err(DomainError::internal_error(
                "Invitation transport unavailable",
            ));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl EventPublisher<DomainError> for HiveOutboxPublisher {
    async fn publish(&self, event: &dyn DomainEvent) -> Result<(), DomainError> {
        self.check(event)?;
        self.inner.publish(event).await
    }

    async fn publish_batch(&self, events: &[Box<dyn DomainEvent>]) -> Result<(), DomainError> {
        for event in events {
            self.check(event.as_ref())?;
        }
        self.inner.publish_batch(events).await
    }

    async fn health_check(&self) -> Result<(), DomainError> {
        self.inner.health_check().await
    }
}

impl ErrorMapper<DomainError> for HiveErrorMapper {
    fn to_service_error(&self, error: DomainError) -> ServiceError {
        match error {
            DomainError::EntityNotFound { entity_type, id } => {
                ServiceError::not_found(format!("{entity_type} with id '{id}' not found"))
            }
            DomainError::InvalidInput { message } => ServiceError::validation(message),
            DomainError::BusinessRuleViolation { rule } => {
                ServiceError::business(format!("Business rule violation: {rule}"))
            }
            DomainError::Unauthorized { operation } => {
                ServiceError::authentication(format!("Unauthorized: {operation}"))
            }
            DomainError::ResourceAlreadyExists {
                resource_type,
                identifier,
            } => ServiceError::conflict(format!(
                "{resource_type} with identifier '{identifier}' already exists"
            )),
            DomainError::ExternalServiceError { service, message } => ServiceError::infrastructure(
                format!("External service error from {service}: {message}"),
            ),
            DomainError::PermissionDenied { message } => ServiceError::authorization(message),
            DomainError::Internal { message } => ServiceError::internal(message),
        }
    }

    fn from_service_error(&self, error: ServiceError) -> DomainError {
        match error {
            ServiceError::Authentication { message, .. } => {
                DomainError::Unauthorized { operation: message }
            }
            ServiceError::Authorization { message, .. } => {
                DomainError::PermissionDenied { message }
            }
            ServiceError::NotFound { message, .. } => DomainError::EntityNotFound {
                entity_type: "Resource".to_string(),
                id: message,
            },
            ServiceError::Infrastructure { message, .. } => DomainError::ExternalServiceError {
                service: "Infrastructure".to_string(),
                message,
            },
            ServiceError::Validation { message, .. } => DomainError::InvalidInput { message },
            ServiceError::Business { message, .. } => {
                DomainError::BusinessRuleViolation { rule: message }
            }
            ServiceError::Timeout { message, .. } => DomainError::ExternalServiceError {
                service: "Timeout".to_string(),
                message,
            },
            ServiceError::ServiceUnavailable { message, .. } => DomainError::ExternalServiceError {
                service: "Unavailable".to_string(),
                message,
            },
            ServiceError::Internal { message, .. } => DomainError::Internal { message },
            ServiceError::Conflict { message, .. } => DomainError::ExternalServiceError {
                service: "Conflict".to_string(),
                message,
            },
            ServiceError::RateLimit { message, .. } => DomainError::ExternalServiceError {
                service: "RateLimit".to_string(),
                message,
            },
        }
    }
}

/// Factory function to create an event publisher with queue config for Hive domain layer
///
/// # Errors
///
/// Returns [`DomainError`] if the publisher cannot be created from the queue config.
pub async fn create_event_publisher_with_queue_config(
    config: &QueueConfig,
) -> Result<Arc<ConcreteEventPublisher>, DomainError> {
    let publisher = create_event_publisher_from_queue_config(config)
        .await
        .map_err(|service_error| HiveErrorMapper.from_service_error(service_error))?;
    signal_queue_status(
        "hive",
        QueueRole::Publisher,
        &classify_publisher(config, publisher.as_ref()),
    );
    Ok(publisher)
}

/// Factory function to create a multi-queue event publisher with specific queue names
/// If `queue_names` is empty, it will handle all queues configured in the `QueueConfig`
///
/// # Examples
///
/// ```rust
/// use std::collections::HashSet;
/// use rustycog::config::QueueConfig;
///
/// // Create a publisher that handles all queues
/// let publisher = create_multi_queue_event_publisher_async(&config, None).await?;
///
/// // Create a publisher that only handles specific queues
/// let mut specific_queues = HashSet::new();
/// specific_queues.insert("organization-events".to_string());
/// specific_queues.insert("invitation-events".to_string());
/// let publisher = create_multi_queue_event_publisher_async(&config, Some(specific_queues)).await?;
/// ```
///
/// # Errors
///
/// Returns [`DomainError`] if the multi-queue publisher cannot be created.
pub async fn create_multi_queue_event_publisher_async<S: BuildHasher>(
    config: &QueueConfig,
    queue_names: Option<HashSet<String, S>>,
) -> Result<Arc<MultiQueueEventPublisher<DomainError>>, DomainError> {
    let queue_names: Option<Vec<String>> = queue_names.map(|names| names.into_iter().collect());
    let signaled = create_signaled_multi_queue_event_publisher(
        "hive",
        config,
        queue_names,
        Arc::new(HiveErrorMapper),
    )
    .await?;
    Ok(signaled.publisher)
}
