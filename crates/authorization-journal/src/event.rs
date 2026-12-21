use crate::{Error, Position};
use chrono::{DateTime, Utc};
use rustycog::{core::error::ServiceError, events::DomainEvent};
use std::collections::HashMap;
use uuid::Uuid;

const KEY: &str = "authorization_position_v1";

/// Add a compact pointer to outbox metadata without modifying the public
/// domain event, its schema version, or the number of events dispatched.
#[derive(Debug)]
pub struct JournalEvent<'a> {
    event: &'a dyn DomainEvent,
    reference: String,
}

impl<'a> JournalEvent<'a> {
    /// # Errors
    /// Refuses a conflicting pointer or invalid journal identity.
    pub fn new(event: &'a dyn DomainEvent, position: Position) -> Result<Self, Error> {
        if !position.valid() || event.metadata().contains_key(KEY) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            event,
            reference: serde_json::to_string(&position).map_err(|_| Error::Invalid)?,
        })
    }
}

impl DomainEvent for JournalEvent<'_> {
    fn event_type(&self) -> &str {
        self.event.event_type()
    }

    fn event_id(&self) -> Uuid {
        self.event.event_id()
    }

    fn aggregate_id(&self) -> Uuid {
        self.event.aggregate_id()
    }

    fn occurred_at(&self) -> DateTime<Utc> {
        self.event.occurred_at()
    }

    fn version(&self) -> u32 {
        self.event.version()
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        self.event.to_json()
    }

    fn metadata(&self) -> HashMap<String, String> {
        let mut metadata = self.event.metadata();
        metadata.insert(KEY.to_owned(), self.reference.clone());
        metadata
    }
}

/// # Errors
/// A malformed reference is a failed delivery; never treat it as untagged.
pub fn event_position(event: &dyn DomainEvent) -> Result<Option<Position>, Error> {
    let metadata = event.metadata();
    let Some(value) = metadata.get(KEY) else {
        return Ok(None);
    };
    if value.len() > 512 {
        return Err(Error::Invalid);
    }
    let position: Position = serde_json::from_str(value).map_err(|_| Error::Invalid)?;
    if !position.valid() || position.root.id() != event.aggregate_id() {
        return Err(Error::Invalid);
    }
    Ok(Some(position))
}
