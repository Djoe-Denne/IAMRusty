use std::collections::HashMap;

use chrono::{DateTime, Utc};
use delivery_envelope::{Binding, DeliveryError, Envelope, Purpose, SealingKey};
use rustycog::core::error::ServiceError;
use rustycog::events::event::{BaseEvent, DomainEvent};
use serde::Serialize;
use uuid::Uuid;

pub const PROFILE_EMAIL_VERIFICATION_REQUESTED: &str = "profile_email_verification_requested";

/// Private delivery intent for proof of a saved profile address (v2).
#[derive(Serialize)]
pub struct ProfileEmailVerificationRequested {
    #[serde(flatten)]
    base: BaseEvent,
    user_id: Uuid,
    email: String,
    delivery: Envelope,
    expires_at: DateTime<Utc>,
}

impl ProfileEmailVerificationRequested {
    /// # Errors
    /// Returns an error if the complete landing URL cannot be sealed for Telegraph.
    pub fn new(
        user_id: Uuid,
        email: String,
        verification_url: &str,
        expires_at: DateTime<Utc>,
        key: &SealingKey,
    ) -> Result<Self, DeliveryError> {
        let mut base = BaseEvent::new(PROFILE_EMAIL_VERIFICATION_REQUESTED.to_owned(), user_id);
        base.version = 2;
        let binding = Binding {
            purpose: Purpose::ProfileVerification,
            event_id: base.event_id,
            aggregate_id: user_id,
            invitation_id: None,
            recipient: &email,
            expires_at,
        };
        let delivery = key.seal(&binding, verification_url)?;
        Ok(Self {
            base,
            user_id,
            email,
            delivery,
            expires_at,
        })
    }
}

impl std::fmt::Debug for ProfileEmailVerificationRequested {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileEmailVerificationRequested")
            .field("event_id", &self.base.event_id)
            .finish_non_exhaustive()
    }
}

impl DomainEvent for ProfileEmailVerificationRequested {
    fn event_type(&self) -> &str {
        PROFILE_EMAIL_VERIFICATION_REQUESTED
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

    fn to_json(&self) -> Result<String, ServiceError> {
        serde_json::to_string(self)
            .map_err(|_| ServiceError::internal("Unable to serialize profile verification intent"))
    }

    fn metadata(&self) -> HashMap<String, String> {
        self.base.metadata.clone()
    }
}
