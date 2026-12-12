use rustycog::core::error::ServiceError;
use rustycog::events::event::{BaseEvent, DomainEvent};
use serde::Serialize;
use std::collections::HashMap;
use uuid::Uuid;

pub const AUTHENTICATOR_CHANGED: &str = "authenticator_changed";

/// Private v1 mail intent. Never include a provisioning URI, factor or recovery code.
#[derive(Serialize)]
pub struct AuthenticatorChanged {
    #[serde(flatten)]
    base: BaseEvent,
    user_id: Uuid,
    email: String,
}

impl AuthenticatorChanged {
    #[must_use]
    pub fn new(user_id: Uuid, email: String) -> Self {
        Self {
            base: BaseEvent::new(AUTHENTICATOR_CHANGED.to_owned(), user_id),
            user_id,
            email,
        }
    }
}

impl std::fmt::Debug for AuthenticatorChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthenticatorChanged")
            .field("event_id", &self.base.event_id)
            .finish_non_exhaustive()
    }
}

impl DomainEvent for AuthenticatorChanged {
    fn event_type(&self) -> &str {
        AUTHENTICATOR_CHANGED
    }
    fn event_id(&self) -> Uuid {
        self.base.event_id
    }
    fn aggregate_id(&self) -> Uuid {
        self.base.aggregate_id
    }
    fn occurred_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.base.occurred_at
    }
    fn version(&self) -> u32 {
        self.base.version
    }
    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|_| ServiceError::internal("Unable to serialize authenticator change notice"))
    }
}
