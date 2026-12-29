//! Notification event processors for Telegraph communication service

use std::sync::Arc;
use telegraph_domain::{
    CommunicationFactory, CommunicationMode, DomainError, EventContext, EventHandler,
    NotificationService,
};
use tracing::info;

/// Database notification event processor - creates notification records in database
pub struct DatabaseNotificationProcessor {
    notification_service: Arc<dyn NotificationService>,
    communication_factory: Arc<CommunicationFactory>,
}

impl DatabaseNotificationProcessor {
    /// Create a new database notification event processor
    pub fn new(
        notification_service: Arc<dyn NotificationService>,
        communication_factory: Arc<CommunicationFactory>,
    ) -> Self {
        Self {
            notification_service,
            communication_factory,
        }
    }

    /// Create database notification from communication
    async fn save_notification_communication(
        &self,
        event: &EventContext,
    ) -> Result<(), DomainError> {
        if telegraph_domain::is_private_delivery(event.event.event_type()) {
            return Err(DomainError::InvalidMessage("Email-only delivery".into()));
        }
        let mut notification_communication = self
            .communication_factory
            .build_notification_communication(event)
            .await?;

        // Key succession transfer in-app notifications idempotently by transfer_id (ADR 0425).
        if matches!(
            event.event_type.as_str(),
            "organization_succession_transfer_invited" | "project_succession_transfer_invited"
        ) {
            if let Ok(json_str) = event.event.to_json() {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                    if let Some(tid) = val
                        .get("data")
                        .unwrap_or(&val)
                        .get("transfer_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    {
                        notification_communication.id = Some(tid);
                    }
                }
            }
        }

        let user_id = notification_communication
            .recipient
            .user_id
            .ok_or_else(|| {
                DomainError::EventProcessingError(
                    "No user ID found in notification communication".to_string(),
                )
            })?;

        info!(
            event_id = %event.event_id,
            event_type = %event.event_type,
            user_id = %user_id,
            title = %notification_communication.title,
            "Creating database notification"
        );

        let (notification, _delivery) = self
            .notification_service
            .create_notification_with_delivery(
                notification_communication,
                CommunicationMode::Notification,
            )
            .await?;

        info!(
            event_id = %event.event_id,
            user_id = %user_id,
            notification_id = %notification.id.ok_or_else(|| {
                DomainError::internal_error("notification missing id after persist")
            })?,
            "Database notification created successfully"
        );

        Ok(())
    }
}

#[async_trait::async_trait]
impl EventHandler for DatabaseNotificationProcessor {
    async fn handle_event(&self, event: &EventContext) -> Result<(), DomainError> {
        info!(
            event_id = %event.event_id,
            event_type = event.event_type.clone(),
            user_id = %event.recipient.user_id.unwrap_or_default(),
            "Processing database notification event"
        );

        // Save the notification to the database
        self.save_notification_communication(event).await?;

        Ok(())
    }

    fn priority(&self) -> u32 {
        100 // Default priority
    }
}
