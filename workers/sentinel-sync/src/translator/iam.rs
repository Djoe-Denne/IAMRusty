//! IAM event -> `OpenFGA` tuple translation.
//!
//! Populated by the `iam-translator` todo if any IAM events end up feeding
//! authorization facts. Most IAM events are lifecycle notifications the
//! authorization model does not need to react to.

use anyhow::Result;
use iam_events::IamDomainEvent;

use super::{Translator, TupleDelta};

#[derive(Default)]
pub struct IamTranslator;

impl IamTranslator {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Translator for IamTranslator {
    fn name(&self) -> &'static str {
        "iam"
    }

    fn translate(&self, raw_event: &serde_json::Value) -> Result<Option<TupleDelta>> {
        let event: IamDomainEvent = match serde_json::from_value(raw_event.clone()) {
            Ok(e) => e,
            Err(_) => return Ok(None),
        };

        match event {
            IamDomainEvent::UserSignedUp(_)
            | IamDomainEvent::UserEmailVerified(_)
            | IamDomainEvent::UserLoggedIn(_)
            | IamDomainEvent::PasswordResetRequested(_)
            | IamDomainEvent::UserSuspended(_)
            | IamDomainEvent::UserReactivated(_)
            | IamDomainEvent::UserDeletionPending(_)
            | IamDomainEvent::UserDeletionCancelled(_)
            | IamDomainEvent::UserErased(_)
            | IamDomainEvent::AccountLifecycleChallengeRequested(_) => {
                Ok(Some(TupleDelta::default()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IamTranslator, Translator};
    use chrono::Utc;
    use iam_events::{IamDomainEvent, UserErasedEvent, UserSuspendedEvent};
    use uuid::Uuid;

    #[test]
    fn translates_iam_lifecycle_events_to_empty_delta_and_ignores_unknown_payloads() {
        let translator = IamTranslator::new();
        assert_eq!(translator.name(), "iam");
        assert!(translator
            .translate(&serde_json::json!({"unknown": true}))
            .expect("unknown")
            .is_none());

        for event in [
            IamDomainEvent::UserSuspended(UserSuspendedEvent::new(
                Uuid::new_v4(),
                "https://iam.test".to_owned(),
                Utc::now(),
            )),
            IamDomainEvent::UserErased(UserErasedEvent::new(
                Uuid::new_v4(),
                "https://iam.test".to_owned(),
                Utc::now(),
            )),
        ] {
            let delta = translator
                .translate(&serde_json::to_value(event).expect("json"))
                .expect("ok")
                .expect("some");
            assert!(delta.writes.is_empty() && delta.deletes.is_empty());
        }
    }
}
