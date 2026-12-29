//! Telegraph event -> `OpenFGA` tuple translation.
//!
//! `NotificationCreated` writes `notification:{id}#recipient@user:{user_id}`
//! so the HTTP mark-read guard can resolve `Write` on `"notification"`.

use anyhow::Result;
use telegraph_events::TelegraphDomainEvent;

use super::{Translator, TupleDelta};
use crate::fga_client::Tuple;

#[derive(Default)]
pub struct TelegraphTranslator;

impl TelegraphTranslator {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Translator for TelegraphTranslator {
    fn name(&self) -> &'static str {
        "telegraph"
    }

    fn translate(&self, raw_event: &serde_json::Value) -> Result<Option<TupleDelta>> {
        let event: TelegraphDomainEvent = match serde_json::from_value(raw_event.clone()) {
            Ok(e) => e,
            Err(_) => return Ok(None),
        };

        let delta = match event {
            TelegraphDomainEvent::NotificationCreated(evt) => {
                TupleDelta::default().write(Tuple::user(
                    "notification",
                    evt.notification_id,
                    "recipient",
                    evt.user_id,
                ))
            }
            TelegraphDomainEvent::NotificationsErased(evt) => {
                let mut d = TupleDelta::default();
                for id in evt.notification_ids {
                    d = d.delete(Tuple::user("notification", id, "recipient", evt.user_id));
                }
                d
            }
        };

        Ok(Some(delta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use telegraph_events::NotificationCreatedEvent;
    use uuid::Uuid;

    fn to_json<T: serde::Serialize>(value: T) -> serde_json::Value {
        serde_json::to_value(value).unwrap()
    }

    #[test]
    fn notification_created_writes_recipient_tuple() {
        let notification_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let evt = TelegraphDomainEvent::NotificationCreated(NotificationCreatedEvent::new(
            notification_id,
            user_id,
            Utc::now(),
        ));
        let delta = TelegraphTranslator::new()
            .translate(&to_json(evt))
            .unwrap()
            .unwrap();
        assert_eq!(delta.writes.len(), 1);
        assert_eq!(delta.writes[0].object_type, "notification");
        assert_eq!(delta.writes[0].relation, "recipient");
        assert_eq!(delta.writes[0].object_id, notification_id.to_string());
        assert_eq!(delta.writes[0].user_id, user_id.to_string());
        assert_eq!(delta.deletes, [] as [Tuple; 0]);
    }

    #[test]
    fn notifications_erased_deletes_all_recipient_tuples() {
        let user_id = Uuid::new_v4();
        let n1 = Uuid::new_v4();
        let n2 = Uuid::new_v4();
        let evt = TelegraphDomainEvent::NotificationsErased(
            telegraph_events::NotificationsErasedEvent::new(user_id, vec![n1, n2], Utc::now()),
        );
        let delta = TelegraphTranslator::new()
            .translate(&to_json(evt))
            .unwrap()
            .unwrap();
        assert_eq!(delta.writes, [] as [Tuple; 0]);
        assert_eq!(delta.deletes.len(), 2);
        assert!(delta
            .deletes
            .iter()
            .all(|t| t.object_type == "notification" && t.relation == "recipient"));
    }
}
