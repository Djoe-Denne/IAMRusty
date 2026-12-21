//! Event extractor adapter implementation using JSON utilities

use crate::event::json_utils::json_to_string_map;
use async_trait::async_trait;
use delivery_envelope::OpeningKey;
use iam_events::AUTHENTICATOR_CHANGED;
use reqwest::Url;
use rustycog::events::DomainEvent;
use serde_json;
use std::collections::HashMap;
use telegraph_domain::{DomainError, EventExtractor};

/// Event extractor adapter that uses JSON utilities to extract template variables
pub struct JsonEventExtractor {
    pub(super) keys: Vec<OpeningKey>,
    pub(super) invitation_page: Option<Url>,
}

impl JsonEventExtractor {
    /// Create a new JSON event extractor
    #[must_use]
    pub const fn new() -> Self {
        Self {
            keys: Vec::new(),
            invitation_page: None,
        }
    }

    /// Accept the current recipient key and at most one retiring key.
    ///
    /// # Errors
    /// Rejects oversized key sets and unsafe landing pages.
    pub fn with_delivery(
        keys: Vec<OpeningKey>,
        invitation_page: Option<&str>,
    ) -> Result<Self, DomainError> {
        if keys.len() > 2 {
            return Err(DomainError::ConfigurationError(
                "Invalid delivery key set".into(),
            ));
        }
        let invitation_page = invitation_page
            .map(super::private_delivery::landing_page)
            .transpose()?;
        Ok(Self {
            keys,
            invitation_page,
        })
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
        let event_json = event
            .to_json()
            .map_err(|_| DomainError::EventProcessingError("Failed to serialize event".into()))?;
        let event_json: serde_json::Value = serde_json::from_str(&event_json)
            .map_err(|_| DomainError::EventProcessingError("Failed to parse event".into()))?;

        if telegraph_domain::is_private_delivery(event.event_type()) {
            return self.private_variables(event, &event_json);
        }
        let data = event_json
            .get("data")
            .ok_or_else(|| DomainError::EventProcessingError("Event data not found".to_string()))?;
        // Convert JSON to HashMap<String, String> for template variables
        json_to_string_map(data)
    }
}
