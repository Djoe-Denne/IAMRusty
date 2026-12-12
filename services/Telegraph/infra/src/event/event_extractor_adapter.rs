//! Event extractor adapter implementation using JSON utilities

use crate::event::json_utils::json_to_string_map;
use async_trait::async_trait;
use iam_events::{
    AUTHENTICATOR_CHANGED, PASSWORD_RESET_REQUESTED, PROFILE_EMAIL_VERIFICATION_REQUESTED,
};
use rustycog::events::DomainEvent;
use serde_json;
use std::collections::HashMap;
use telegraph_domain::{DomainError, EventExtractor};
use tracing::debug;

/// Event extractor adapter that uses JSON utilities to extract template variables
pub struct JsonEventExtractor;

impl JsonEventExtractor {
    /// Create a new JSON event extractor
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Default for JsonEventExtractor {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl EventExtractor for JsonEventExtractor {
    /// Extract template variables from a domain event
    async fn extract_variables(
        &self,
        event: &dyn DomainEvent,
    ) -> Result<HashMap<String, String>, DomainError> {
        if event.event_type() == AUTHENTICATOR_CHANGED {
            // This flat private intent has no `data` envelope. Its recipient
            // belongs to the event context; the static notice needs no variables.
            return Ok(HashMap::new());
        }
        // Serialize the domain event to JSON
        let event_json = event.to_json().map_err(|e| {
            DomainError::EventProcessingError(format!("Failed to serialize event to JSON: {e}"))
        })?;
        let event_json: serde_json::Value = serde_json::from_str(&event_json).map_err(|e| {
            DomainError::EventProcessingError(format!("Failed to parse event to JSON: {e}"))
        })?;

        if event.event_type() == PROFILE_EMAIL_VERIFICATION_REQUESTED {
            // The transport has already unwrapped the flat v1 outbox payload.
            // Do not log it: the verification URL carries the capability.
            return json_to_string_map(&event_json);
        }
        let data = event_json
            .get("data")
            .ok_or_else(|| DomainError::EventProcessingError("Event data not found".to_string()))?;
        if event.event_type() != PASSWORD_RESET_REQUESTED
            && data.get("verification_token").is_none()
        {
            debug!("Event JSON: {}", event_json);
        }
        // Convert JSON to HashMap<String, String> for template variables
        json_to_string_map(data)
    }
}
