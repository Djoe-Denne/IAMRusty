//! Process event command for Telegraph application

use async_trait::async_trait;
use serde_json;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

use crate::error::{command_error_from_boxed, command_error_from_domain};
use crate::usecase::EventProcessingUseCaseTrait;
use iam_events::DomainEvent;
use rustycog::command::{Command, CommandError, CommandErrorMapper, CommandHandler};

/// Command to process an IAM domain event
#[derive(Debug, Clone)]
pub struct ProcessEventCommand {
    /// Command ID for tracking
    pub id: Uuid,
    /// Message recipient information extracted from the event
    pub recipient: SendMessageRecipient,
    /// Message content (dummy for now)
    pub event: Arc<dyn DomainEvent>,
    /// Processing attempt number
    pub attempt: u32,
    /// Additional context metadata
    pub metadata: HashMap<String, String>,
    /// Original event ID
    pub original_event_id: Uuid,
    /// Event type
    pub event_type: String,
}

/// Recipient information for send message command
#[derive(Debug, Clone)]
pub struct SendMessageRecipient {
    /// User ID (if known)
    pub user_id: Option<Uuid>,
    /// Email address (for email messages)
    pub email: Option<String>,
}

impl ProcessEventCommand {
    /// Create a new process event command from an IAM domain event
    pub fn new(event: Arc<dyn DomainEvent>) -> Self {
        let recipient = Self::extract_recipient_from_event(&event);

        Self {
            id: Uuid::new_v4(),
            recipient,
            event_type: event.event_type().to_string(),
            original_event_id: event.event_id(),
            event,
            attempt: 1,
            metadata: HashMap::new(),
        }
    }

    /// Extract recipient information from domain event
    fn extract_recipient_from_event(event: &Arc<dyn DomainEvent>) -> SendMessageRecipient {
        let parsed = event
            .to_json()
            .ok()
            .and_then(|json_str| serde_json::from_str::<serde_json::Value>(&json_str).ok());
        let data = parsed
            .as_ref()
            .map(|value| value.get("data").unwrap_or(value));

        let user_id = match event.event_type() {
            // A Hive aggregate is an organization, never the invitation recipient.
            "invitation_created" => None,
            "organization_succession_transfer_invited" | "project_succession_transfer_invited" => {
                data.and_then(|d| d.get("nominee_user_id"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
            }
            "user_erased" | "account_lifecycle_challenge_requested" => data
                .and_then(|d| d.get("user_id"))
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .or_else(|| Some(event.aggregate_id())),
            _ => Some(event.aggregate_id()),
        };

        let email = parsed.as_ref().and_then(|value| {
            if matches!(
                event.event_type(),
                "organization_succession_transfer_invited" | "project_succession_transfer_invited"
            ) {
                value.get("data").unwrap_or(value)["nominee_email"]
                    .as_str()
                    .map(str::to_owned)
            } else if telegraph_domain::is_private_delivery(event.event_type()) {
                value.get("data").unwrap_or(value)["email"]
                    .as_str()
                    .map(str::to_owned)
            } else {
                Self::extract_email_from_json(value)
            }
        });

        SendMessageRecipient { user_id, email }
    }

    /// Extract email from JSON recursively
    fn extract_email_from_json(value: &serde_json::Value) -> Option<String> {
        if let serde_json::Value::Object(obj) = value {
            // Try to find email field directly
            if let Some(serde_json::Value::String(email)) = obj.get("email") {
                return Some(email.clone());
            }

            // Search recursively in nested objects
            for val in obj.values() {
                if let Some(email) = Self::extract_email_from_json(val) {
                    return Some(email);
                }
            }
        }
        None
    }

    /// Set the attempt number
    #[must_use]
    pub const fn with_attempt(mut self, attempt: u32) -> Self {
        self.attempt = attempt;
        self
    }

    /// Add metadata
    #[must_use]
    pub fn with_metadata(mut self, key: String, value: String) -> Self {
        self.metadata.insert(key, value);
        self
    }

    /// Get the original event ID
    #[must_use]
    pub const fn event_id(&self) -> Uuid {
        self.original_event_id
    }

    /// Get the event type
    #[must_use]
    pub fn event_type(&self) -> &str {
        &self.event_type
    }

    /// Get the user ID associated with the event
    #[must_use]
    pub const fn user_id(&self) -> Option<Uuid> {
        self.recipient.user_id
    }
}

#[async_trait]
impl Command for ProcessEventCommand {
    type Result = ();

    fn command_type(&self) -> &'static str {
        "process_event"
    }

    fn command_id(&self) -> Uuid {
        self.id
    }

    fn validate(&self) -> Result<(), CommandError> {
        // Validate that we have a valid original event ID
        if self.original_event_id == Uuid::nil() {
            return Err(CommandError::validation(
                "invalid_event_id",
                "Original event ID cannot be nil",
            ));
        }

        if self.event_type.is_empty() {
            return Err(CommandError::validation(
                "empty_event_type",
                "Event type cannot be empty",
            ));
        }

        if self.attempt == 0 {
            return Err(CommandError::validation(
                "invalid_attempt",
                "Attempt number must be greater than 0",
            ));
        }

        // Validate that we have at least some recipient information
        if self.recipient.user_id.is_none() && self.recipient.email.is_none() {
            return Err(CommandError::validation(
                "invalid_recipient",
                "Recipient must have either user_id or email",
            ));
        }

        Ok(())
    }
}

/// Command handler for processing IAM domain events
pub struct ProcessEventCommandHandler<E>
where
    E: EventProcessingUseCaseTrait + ?Sized,
{
    event_processing_usecase: Arc<E>,
}

impl<E> ProcessEventCommandHandler<E>
where
    E: EventProcessingUseCaseTrait + ?Sized,
{
    /// Create a new process event command handler
    pub const fn new(event_processing_usecase: Arc<E>) -> Self {
        Self {
            event_processing_usecase,
        }
    }
}

#[async_trait]
impl<E> CommandHandler<ProcessEventCommand> for ProcessEventCommandHandler<E>
where
    E: EventProcessingUseCaseTrait + ?Sized,
{
    async fn handle(&self, command: ProcessEventCommand) -> Result<(), CommandError> {
        self.event_processing_usecase
            .process_event(command)
            .await
            .map_err(|e| command_error_from_domain(&e))
    }
}

/// Error mapper for process event commands
pub struct ProcessEventErrorMapper;

impl CommandErrorMapper for ProcessEventErrorMapper {
    fn map_error(&self, error: Box<dyn std::error::Error + Send + Sync>) -> CommandError {
        command_error_from_boxed(error)
    }
}
