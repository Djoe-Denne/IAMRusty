//! Event processors for Telegraph communication service

pub mod email;
pub mod notification;
pub mod reset_delivery;

// Re-export all processor types and traits from the processor submodule
pub use processor::{
    CompositeEventProcessor, DatabaseNotificationProcessor, EmailEventProcessor, EventHandlerConfig,
};

mod processor {
    //! Core processor definitions and composite processor

    pub use super::email::EmailEventProcessor;
    pub use super::notification::DatabaseNotificationProcessor;
    use super::reset_delivery::ResetEmailDelivery;
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::sync::Arc;
    use telegraph_domain::{
        CommunicationFactory, DomainError, EmailService, EventContext, EventHandler,
        EventProcessor, NotificationService,
    };
    use tracing::{error, info, warn};

    pub struct EventHandlerConfig {
        pub event_mapping: HashMap<String, Vec<String>>,
    }

    /// Composite event processor that routes events to multiple processors
    pub struct CompositeEventProcessor {
        event_handlers: HashMap<String, Arc<dyn EventHandler>>,
        config: EventHandlerConfig,
    }

    impl CompositeEventProcessor {
        /// Create a new composite event processor
        #[must_use]
        pub fn new(config: EventHandlerConfig) -> Self {
            Self {
                event_handlers: HashMap::new(),
                config,
            }
        }

        /// Add an event handler to the composite
        #[must_use]
        pub fn add_handler(mut self, name: String, handler: Arc<dyn EventHandler>) -> Self {
            self.event_handlers.insert(name, handler);
            self
        }

        /// Create a composite processor with all communication types
        pub fn with_all_processors(
            config: EventHandlerConfig,
            email_service: Arc<EmailService>,
            communication_factory: Arc<CommunicationFactory>,
            notification_service: Arc<dyn NotificationService>,
            reset_delivery: ResetEmailDelivery,
        ) -> Self {
            Self::new(config)
                .add_handler(
                    "email".to_string(),
                    Arc::new(EmailEventProcessor::new(
                        email_service,
                        communication_factory.clone(),
                        reset_delivery,
                    )),
                )
                .add_handler(
                    "notification".to_string(),
                    Arc::new(DatabaseNotificationProcessor::new(
                        notification_service.clone(),
                        communication_factory,
                    )),
                )
                .add_handler(
                    "erasure".to_string(),
                    Arc::new(AccountErasureEventProcessor::new(notification_service)),
                )
        }
    }

    /// Consumes `user_erased` asynchronously to purge notifications/deliveries and emit `NotificationsErased`.
    pub struct AccountErasureEventProcessor {
        notification_service: Arc<dyn NotificationService>,
    }

    impl AccountErasureEventProcessor {
        #[must_use]
        pub fn new(notification_service: Arc<dyn NotificationService>) -> Self {
            Self {
                notification_service,
            }
        }
    }

    #[async_trait]
    impl EventHandler for AccountErasureEventProcessor {
        async fn handle_event(&self, event: &EventContext) -> Result<(), DomainError> {
            let user_id = event.recipient.user_id.ok_or_else(|| {
                DomainError::EventProcessingError(
                    "user_erased event missing target user_id".to_owned(),
                )
            })?;
            let erased = self
                .notification_service
                .erase_user_notifications(user_id)
                .await?;
            info!(
                event_id = %event.event_id,
                user_id = %user_id,
                erased_count = erased.len(),
                "Erased Telegraph notifications for deleted account"
            );
            Ok(())
        }

        fn priority(&self) -> u32 {
            100
        }
    }

    // Implement EventHandler trait for CompositeEventProcessor
    #[async_trait]
    impl EventHandler for CompositeEventProcessor {
        async fn handle_event(&self, event: &EventContext) -> Result<(), DomainError> {
            let mut errors = Vec::new();
            let mut processed_count = 0;

            if let Some(handlers) = self.config.event_mapping.get(&event.event_type) {
                for handler in handlers {
                    let handler_impl = self.event_handlers.get(handler).ok_or_else(|| {
                        DomainError::internal_error(format!(
                            "event handler missing from map: {handler}"
                        ))
                    })?;
                    match handler_impl.handle_event(event).await {
                        Ok(()) => {
                            processed_count += 1;
                        }
                        Err(e) => {
                            error!(
                                event_type = event.event_type,
                                event_id = %event.event_id,
                                error = %e,
                                "Event handler failed to handle event"
                            );
                            errors.push(e);
                        }
                    }
                }
            }

            if !errors.is_empty() {
                warn!(
                    event_type = event.event_type,
                    event_id = %event.event_id,
                    errors_count = errors.len(),
                    processed_count = processed_count,
                    "Some handlers failed to handle event"
                );

                // Return the first error, but log all of them
                if let Some(first) = errors.into_iter().next() {
                    return Err(first);
                }
            }

            if processed_count == 0 {
                warn!(
                    event_type = event.event_type,
                    event_id = %event.event_id,
                    "No handlers handled this event type"
                );
            } else {
                info!(
                    event_type = event.event_type,
                    event_id = %event.event_id,
                    processed_count = processed_count,
                    "Event processed successfully by all applicable handlers"
                );
            }

            Ok(())
        }

        fn priority(&self) -> u32 {
            // Use default priority for composite processor
            100
        }
    }

    // Implement EventProcessor trait for CompositeEventProcessor
    #[async_trait]
    impl EventProcessor for CompositeEventProcessor {
        async fn process_event(&self, event: &EventContext) -> Result<(), DomainError> {
            // Delegate to EventHandler implementation
            self.handle_event(event).await
        }

        fn get_handlers_for_event(&self, event_type: &str) -> Vec<&dyn EventHandler> {
            self.config
                .event_mapping
                .get(event_type)
                .map_or_else(Vec::new, |handlers| {
                    handlers
                        .iter()
                        .filter_map(|handler| {
                            self.event_handlers
                                .get(handler)
                                .map(std::convert::AsRef::as_ref)
                        })
                        .collect()
                })
        }
    }
}
