//! Email event processor for Telegraph communication service

use async_trait::async_trait;
use iam_events::PASSWORD_RESET_REQUESTED;
use std::sync::Arc;
use telegraph_domain::service::EmailService;
use telegraph_domain::{CommunicationFactory, DomainError, EventContext, EventHandler};
use tracing::info;

use super::reset_delivery::ResetEmailDelivery;

/// Email communication event processor
pub struct EmailEventProcessor {
    email_service: Arc<EmailService>,
    communication_factory: Arc<CommunicationFactory>,
    reset_delivery: ResetEmailDelivery,
}

impl EmailEventProcessor {
    /// Create a new email event processor
    #[must_use]
    pub const fn new(
        email_service: Arc<EmailService>,
        communication_factory: Arc<CommunicationFactory>,
        reset_delivery: ResetEmailDelivery,
    ) -> Self {
        Self {
            email_service,
            communication_factory,
            reset_delivery,
        }
    }

    /// Process an IAM domain event with the communication factory.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError`] if the email cannot be built, has no recipient, or fails to send.
    pub async fn process(&self, event: &EventContext) -> Result<(), DomainError> {
        info!(
            event_id = %event.event_id,
            event_type = event.event_type.clone(),
            user_id = %event.recipient.user_id.unwrap_or_default(),
            "Processing email event"
        );

        // Build email communication using the factory
        let email_communication = self
            .communication_factory
            .build_email_communication(event)
            .await;

        if event.event_type == PASSWORD_RESET_REQUESTED {
            let email_communication = email_communication.map_err(|_| {
                DomainError::EventProcessingError("Failed to build password reset email".to_owned())
            })?;
            return self
                .reset_delivery
                .deliver(
                    event.event_id,
                    event.event.occurred_at(),
                    &email_communication,
                    &self.email_service,
                )
                .await;
        }

        let email_communication = email_communication?;
        // Validate recipient has email
        let email = email_communication
            .recipient
            .email
            .as_ref()
            .ok_or_else(|| {
                DomainError::EventProcessingError(
                    "No email address found in communication".to_string(),
                )
            })?;

        // Send the email using the communication content
        self.email_service.send_email(&email_communication).await?;

        info!(
            event_id = %event.event_id,
            event_type = event.event_type.clone(),
            email = %email,
            subject = %email_communication.subject,
            "Email sent successfully using communication factory"
        );

        Ok(())
    }
}

#[async_trait]
impl EventHandler for EmailEventProcessor {
    async fn handle_event(&self, event: &EventContext) -> Result<(), DomainError> {
        self.process(event).await
    }

    fn priority(&self) -> u32 {
        100 // Default priority
    }
}
