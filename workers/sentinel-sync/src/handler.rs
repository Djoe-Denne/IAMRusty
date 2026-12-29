//! `EventHandler` implementation that wires the translators, idempotency
//! ledger, and `OpenFGA` write client together.

use std::sync::Arc;

use async_trait::async_trait;
use authorization_journal::{event_position, Position};
use rustycog::core::error::ServiceError;
use rustycog::events::{DomainEvent, EventHandler};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::authorization::Ordered;
use crate::fga_client::OpenFgaWriteClient;
use crate::idempotency::EventLedger;
use crate::translator::{Translator, TupleDelta};

pub struct SyncEventHandler {
    translators: Vec<Arc<dyn Translator>>,
    ledger: Arc<dyn EventLedger>,
    fga: OpenFgaWriteClient,
    ordered: Option<Arc<Ordered>>,
    require_ordered: bool,
}

#[derive(Debug, Clone, Copy)]
struct LifecycleOrder {
    project_id: Uuid,
    revision: i64,
}

impl SyncEventHandler {
    pub fn new(
        translators: Vec<Arc<dyn Translator>>,
        ledger: Arc<dyn EventLedger>,
        fga: OpenFgaWriteClient,
    ) -> Self {
        Self {
            translators,
            ledger,
            fga,
            ordered: None,
            require_ordered: true,
        }
    }

    /// Explicitly opt out of the ordered-journal requirement for isolated
    /// translator test fixtures that do not boot the durable recovery worker.
    #[must_use]
    pub const fn allow_unordered_for_tests(mut self) -> Self {
        self.require_ordered = false;
        self
    }

    /// The live worker requires both writer capabilities. Existing translator
    /// fixtures can still exercise individual event contracts in isolation.
    #[must_use]
    pub fn with_authorization(mut self, ordered: Arc<Ordered>) -> Self {
        self.ordered = Some(ordered);
        self
    }

    async fn project(&self, event_id: Uuid, position: Position) -> Result<(), ServiceError> {
        let Some(ordered) = &self.ordered else {
            return Err(ServiceError::infrastructure("JOURNAL_UNAVAILABLE"));
        };
        if ordered.deliver(position, event_id).await.is_err() {
            self.fail_delivery(event_id, "JOURNAL_PROJECTION_INCOMPLETE")
                .await;
            return Err(ServiceError::infrastructure(
                "JOURNAL_PROJECTION_INCOMPLETE",
            ));
        }
        self.complete_event(event_id).await
    }

    /// Try every translator in order until one claims the event. Returns the
    /// resulting delta (possibly empty) or `None` if no translator recognized
    /// the payload. A claimed failure must never fall through to another
    /// translator or become a completed unknown-event no-op.
    fn translate(
        &self,
        raw_event: &serde_json::Value,
    ) -> Result<Option<(TupleDelta, &'static str)>, &'static str> {
        for translator in &self.translators {
            match translator.translate(raw_event) {
                Ok(Some(delta)) => return Ok(Some((delta, translator.name()))),
                Ok(None) => {}
                Err(error) => {
                    // Translator errors may contain untrusted payload fields.
                    // Preserve only the principal-resolution code we own.
                    return Err(if error.to_string() == "EVENT_PRINCIPAL_UNRESOLVED" {
                        "EVENT_PRINCIPAL_UNRESOLVED"
                    } else {
                        "EVENT_TRANSLATION_FAILED"
                    });
                }
            }
        }
        Ok(None)
    }

    async fn complete_event(&self, event_id: Uuid) -> Result<(), ServiceError> {
        self.ledger
            .complete(event_id)
            .await
            .map_err(|error| ServiceError::internal(format!("ledger.complete failed: {error}")))
    }

    async fn complete_with_lifecycle(
        &self,
        event_id: Uuid,
        visibility_order: Option<&LifecycleOrder>,
    ) -> Result<(), ServiceError> {
        if let Some(order) = visibility_order {
            self.ledger
                .complete_visibility_change(order.project_id, order.revision)
                .await
                .map_err(|error| {
                    ServiceError::internal(format!("lifecycle revision completion failed: {error}"))
                })?;
        }
        self.complete_event(event_id).await
    }

    async fn fail_delivery(&self, event_id: Uuid, error_message: &str) {
        if self.ledger.fail(event_id, error_message).await.is_err() {
            warn!(event_id = %event_id, code = "EVENT_LEDGER_FAILURE", "failed to mark event delivery as failed");
        }
    }

    async fn gate_lifecycle(
        &self,
        event_id: Uuid,
        visibility_order: Option<&LifecycleOrder>,
    ) -> Result<bool, ServiceError> {
        let Some(order) = visibility_order else {
            return Ok(true);
        };
        let is_next = self
            .ledger
            .begin_visibility_change(order.project_id, order.revision)
            .await
            .map_err(|error| {
                ServiceError::infrastructure(format!(
                    "lifecycle revision is not ready for processing: {error}"
                ))
            })?;
        if is_next {
            return Ok(true);
        }
        debug!(
            event_id = %event_id,
            project_id = %order.project_id,
            revision = order.revision,
            "obsolete lifecycle event, skipping"
        );
        self.complete_event(event_id).await?;
        Ok(false)
    }

    async fn reject_unbound_authorization(
        &self,
        event_id: Uuid,
        event_type: &str,
        raw: &serde_json::Value,
    ) -> Result<(), ServiceError> {
        if !unbound_authorization(event_type, raw) {
            return Ok(());
        }
        if self.require_ordered && self.ordered.is_none() {
            self.fail_delivery(event_id, "JOURNAL_UNAVAILABLE").await;
            return Err(ServiceError::infrastructure("JOURNAL_UNAVAILABLE"));
        }
        if self.ordered.is_some() {
            self.fail_delivery(event_id, "UNBOUND_AUTHORIZATION_EVENT")
                .await;
            return Err(ServiceError::internal("UNBOUND_AUTHORIZATION_EVENT"));
        }
        Ok(())
    }
}

/// Rebuild `{ event_type, data }` when the transport delivered a flat payload.
#[must_use]
pub fn canonical_event_envelope(event_type: &str, raw: serde_json::Value) -> serde_json::Value {
    if raw
        .get("event_type")
        .and_then(serde_json::Value::as_str)
        .is_some()
        && raw.get("data").is_some()
    {
        return raw;
    }
    serde_json::json!({
        "event_type": event_type,
        "data": raw,
    })
}

#[must_use]
pub fn is_manifesto_event_type(event_type: &str) -> bool {
    event_type.starts_with("project_")
        || event_type.starts_with("member_")
        || event_type.starts_with("permission_")
        || event_type.starts_with("component_")
}

fn payload_object(raw: &serde_json::Value) -> &serde_json::Value {
    raw.get("data").unwrap_or(raw)
}

fn lifecycle_order(raw: &serde_json::Value) -> Result<Option<LifecycleOrder>, ServiceError> {
    let event_type = raw
        .get("event_type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ServiceError::internal("event envelope missing event_type"))?;
    let payload = payload_object(raw);
    let revision_field = match event_type {
        "project_visibility_changed" => "visibility_revision",
        "project_suspended" | "project_resumed" | "project_archived" | "project_unarchived" => {
            "lifecycle_revision"
        }
        _ => return Ok(None),
    };
    let revision = payload
        .get(revision_field)
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    if revision <= 0 {
        return Ok(None);
    }
    let project_id = payload
        .get("project_id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ServiceError::internal("lifecycle event missing project_id"))?;
    let project_id = Uuid::parse_str(project_id)
        .map_err(|error| ServiceError::internal(format!("lifecycle project_id: {error}")))?;
    Ok(Some(LifecycleOrder {
        project_id,
        revision,
    }))
}

#[async_trait]
impl EventHandler for SyncEventHandler {
    async fn handle_event(&self, event: Box<dyn DomainEvent>) -> Result<(), ServiceError> {
        let event_id = event.event_id();
        let event_type = event.event_type().to_string();
        let position = event_position(event.as_ref())
            .map_err(|_| ServiceError::internal("INVALID_AUTHORIZATION_POSITION"))?;

        let should_process = self
            .ledger
            .begin(event_id)
            .await
            .map_err(|e| ServiceError::internal(format!("ledger.begin failed: {e}")))?;
        // A duplicate may be the only remaining wakeup after an acknowledgment
        // was lost. The durable per-root ledger suppresses all repeated effects.
        if let Some(position) = position {
            return self.project(event_id, position).await;
        }
        if !should_process {
            debug!(event_id = %event_id, event_type = %event_type, "completed duplicate event, skipping");
            return Ok(());
        }

        let raw = event.to_json().and_then(|s| {
            serde_json::from_str::<serde_json::Value>(&s)
                .map_err(|e| ServiceError::internal(format!("event json decode: {e}")))
        })?;
        let raw = canonical_event_envelope(&event_type, raw);
        self.reject_unbound_authorization(event_id, &event_type, &raw)
            .await?;
        let visibility_order = lifecycle_order(&raw)?;
        if !self
            .gate_lifecycle(event_id, visibility_order.as_ref())
            .await?
        {
            return Ok(());
        }

        let translated = match self.translate(&raw) {
            Ok(translated) => translated,
            Err(code) => {
                self.fail_delivery(event_id, code).await;
                return Err(ServiceError::internal(code));
            }
        };
        let Some((delta, translator_name)) = translated else {
            if is_manifesto_event_type(&event_type) {
                let error_message = format!("manifesto event {event_type} could not be decoded");
                self.fail_delivery(event_id, &error_message).await;
                return Err(ServiceError::internal(error_message));
            }
            debug!(event_id = %event_id, event_type = %event_type, "no translator claimed event");
            self.complete_event(event_id).await?;
            return Ok(());
        };

        if delta.is_empty() {
            debug!(
                event_id = %event_id,
                event_type = %event_type,
                translator = translator_name,
                "translator produced empty delta"
            );
            self.complete_with_lifecycle(event_id, visibility_order.as_ref())
                .await?;
            return Ok(());
        }

        if self.ordered.is_some() && matches!(translator_name, "hive" | "manifesto") {
            self.fail_delivery(event_id, "UNBOUND_AUTHORIZATION_DELTA")
                .await;
            return Err(ServiceError::internal("UNBOUND_AUTHORIZATION_DELTA"));
        }
        if self
            .fga
            .write_idempotent(&delta.writes, &delta.deletes)
            .await
            .is_err()
        {
            // FGA error bodies may echo subjects or other caller-controlled
            // values. Keep both delivery ledger and outward errors opaque.
            self.fail_delivery(event_id, "OPENFGA_WRITE_FAILED").await;
            return Err(ServiceError::infrastructure("OPENFGA_WRITE_FAILED"));
        }

        self.complete_with_lifecycle(event_id, visibility_order.as_ref())
            .await?;

        info!(
            event_id = %event_id,
            event_type = %event_type,
            translator = translator_name,
            writes = delta.writes.len(),
            deletes = delta.deletes.len(),
            "applied tuple delta"
        );
        Ok(())
    }

    fn supports_event_type(&self, _event_type: &str) -> bool {
        true
    }
}

fn unbound_authorization(event_type: &str, raw: &serde_json::Value) -> bool {
    let protected = |kind: &str| {
        matches!(
            kind,
            "organization_created"
                | "organization_deleted"
                | "organization_succession_transfer_accepted"
                | "member_joined"
                | "member_roles_updated"
                | "member_removed"
                | "project_created"
                | "project_deleted"
                | "project_visibility_changed"
                | "project_archived"
                | "project_unarchived"
                | "project_suspended"
                | "project_resumed"
                | "project_ownership_transferred"
                | "project_succession_transfer_accepted"
                | "component_added"
                | "component_removed"
                | "member_added"
                | "member_permissions_updated"
                | "permission_granted"
                | "permission_revoked"
        )
    };
    protected(event_type)
        || raw
            .get("event_type")
            .and_then(serde_json::Value::as_str)
            .is_some_and(protected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_position_cannot_turn_a_delayed_grant_into_an_ordinary_write() {
        let old = serde_json::json!({"event_type":"permission_granted","data":{}});
        assert!(unbound_authorization("unknown", &old));
        assert!(unbound_authorization(
            "member_joined",
            &serde_json::json!({})
        ));
        assert!(!unbound_authorization(
            "notification_created",
            &serde_json::json!({})
        ));
    }
    use chrono::Utc;
    use manifesto_events::{ManifestoDomainEvent, ProjectCreatedEvent};
    use rustycog::events::DomainEvent;

    #[test]
    fn wraps_flat_kafka_payload() {
        let project_id = Uuid::new_v4();
        let flat = serde_json::json!({
            "event_id": Uuid::new_v4(),
            "aggregate_id": project_id,
            "event_type": "member_removed",
            "project_id": project_id,
            "member_id": Uuid::new_v4(),
            "user_id": Uuid::new_v4(),
            "removed_by": Uuid::new_v4(),
            "removed_at": Utc::now(),
        });
        let wrapped = canonical_event_envelope("member_removed", flat);
        assert_eq!(
            wrapped
                .get("event_type")
                .and_then(serde_json::Value::as_str),
            Some("member_removed")
        );
        assert!(wrapped.get("data").is_some());
    }

    #[test]
    fn keeps_already_enveloped_payload() {
        let evt = ManifestoDomainEvent::ProjectCreated(ProjectCreatedEvent::new(
            Uuid::new_v4(),
            "demo".into(),
            "personal".into(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            "private".into(),
            Utc::now(),
        ));
        let raw: serde_json::Value = serde_json::from_str(&evt.to_json().unwrap()).unwrap();
        let wrapped = canonical_event_envelope("project_created", raw.clone());
        assert_eq!(wrapped, raw);
    }

    #[test]
    fn manifesto_undecodable_types_are_detected() {
        assert!(is_manifesto_event_type("project_created"));
        assert!(is_manifesto_event_type("member_removed"));
        assert!(is_manifesto_event_type("permission_revoked"));
        assert!(is_manifesto_event_type("component_added"));
        assert!(!is_manifesto_event_type("organization_created"));
    }

    #[test]
    fn lifecycle_order_reads_visibility_and_status_revisions() {
        let project_id = Uuid::new_v4();
        let visibility = serde_json::json!({
            "event_type": "project_visibility_changed",
            "data": {
                "project_id": project_id,
                "visibility_revision": 4
            }
        });
        let order = lifecycle_order(&visibility).unwrap().unwrap();
        assert_eq!(order.revision, 4);
        let suspend = serde_json::json!({
            "event_type": "project_suspended",
            "data": {
                "project_id": project_id,
                "lifecycle_revision": 7
            }
        });
        let order = lifecycle_order(&suspend).unwrap().unwrap();
        assert_eq!(order.revision, 7);
        let v1 = serde_json::json!({
            "event_type": "project_archived",
            "data": { "project_id": project_id }
        });
        assert!(lifecycle_order(&v1).unwrap().is_none());
    }

    use std::collections::HashMap;
    use std::sync::Arc;

    use manifesto_events::{
        MemberRemovedEvent, PermissionGrantedEvent, ProjectVisibilityChangedEvent,
    };
    use rustycog::config::OpenFgaClientConfig;
    use rustycog::core::error::ServiceError;
    use rustycog::events::EventHandler;

    use crate::fga_client::OpenFgaWriteClient;
    use crate::idempotency::{EventLedger, InMemoryEventLedger};
    use crate::translator::manifesto::ManifestoTranslator;

    #[derive(Debug)]
    struct JsonDomainEvent {
        event_id: Uuid,
        event_type: String,
        aggregate_id: Uuid,
        json: serde_json::Value,
    }

    impl DomainEvent for JsonDomainEvent {
        fn event_type(&self) -> &str {
            &self.event_type
        }

        fn event_id(&self) -> Uuid {
            self.event_id
        }

        fn aggregate_id(&self) -> Uuid {
            self.aggregate_id
        }

        fn occurred_at(&self) -> chrono::DateTime<Utc> {
            Utc::now()
        }

        fn version(&self) -> u32 {
            1
        }

        fn to_json(&self) -> Result<String, ServiceError> {
            serde_json::to_string(&self.json)
                .map_err(|error| ServiceError::internal(format!("json: {error}")))
        }

        fn metadata(&self) -> HashMap<String, String> {
            HashMap::new()
        }
    }

    fn dummy_handler() -> (SyncEventHandler, Arc<InMemoryEventLedger>) {
        let ledger = Arc::new(InMemoryEventLedger::new());
        let fga = OpenFgaWriteClient::new(OpenFgaClientConfig {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1,
            store_id: "test-store".to_string(),
            authorization_model_id: None,
            api_token: None,
            cache_ttl_seconds: Some(0),
        })
        .expect("dummy fga");
        let handler = SyncEventHandler::new(
            vec![Arc::new(ManifestoTranslator::new())],
            ledger.clone(),
            fga,
        )
        .allow_unordered_for_tests();
        (handler, ledger)
    }

    #[tokio::test]
    async fn flat_v1_member_removed_is_noop_and_completes() {
        let (handler, ledger) = dummy_handler();
        let inner = MemberRemovedEvent::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Utc::now(),
        );
        let event_id = inner.base.event_id;
        let event = JsonDomainEvent {
            event_id,
            event_type: "member_removed".to_string(),
            aggregate_id: inner.project_id,
            json: serde_json::to_value(&inner).expect("flat payload"),
        };
        handler
            .handle_event(Box::new(event))
            .await
            .expect("v1 remove is a no-op");
        assert!(!ledger.begin(event_id).await.unwrap());
    }

    #[tokio::test]
    async fn enveloped_v1_member_removed_is_noop() {
        let (handler, _) = dummy_handler();
        let event = ManifestoDomainEvent::MemberRemoved(MemberRemovedEvent::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Utc::now(),
        ));
        handler
            .handle_event(Box::new(event))
            .await
            .expect("enveloped v1 no-op");
    }

    #[tokio::test]
    async fn undecodable_manifesto_event_is_not_completed() {
        let (handler, ledger) = dummy_handler();
        let event_id = Uuid::new_v4();
        let event = JsonDomainEvent {
            event_id,
            event_type: "project_created".to_string(),
            aggregate_id: Uuid::new_v4(),
            json: serde_json::json!({ "garbage": true }),
        };
        assert!(handler.handle_event(Box::new(event)).await.is_err());
        assert!(ledger.begin(event_id).await.unwrap());
    }

    #[tokio::test]
    async fn later_lifecycle_revision_wins_and_older_is_skipped() {
        let (handler, _) = dummy_handler();
        let project_id = Uuid::new_v4();
        let newer = ManifestoDomainEvent::ProjectVisibilityChanged(
            ProjectVisibilityChangedEvent::new(
                project_id,
                "personal".into(),
                Uuid::new_v4(),
                "private".into(),
                "private".into(),
                Uuid::new_v4(),
                Utc::now(),
            )
            .with_visibility_revision(5),
        );
        handler
            .handle_event(Box::new(newer))
            .await
            .expect("newer revision");
        let older = ManifestoDomainEvent::ProjectVisibilityChanged(
            ProjectVisibilityChangedEvent::new(
                project_id,
                "personal".into(),
                Uuid::new_v4(),
                "private".into(),
                "internal".into(),
                Uuid::new_v4(),
                Utc::now(),
            )
            .with_visibility_revision(2),
        );
        handler
            .handle_event(Box::new(older))
            .await
            .expect("older revision skipped");
    }

    #[tokio::test]
    async fn v2_permission_granted_needs_openfga_and_stays_retryable_on_failure() {
        let (handler, ledger) = dummy_handler();
        let event = ManifestoDomainEvent::PermissionGranted(PermissionGrantedEvent::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            "project".into(),
            "read".into(),
            Uuid::new_v4(),
            Utc::now(),
        ));
        let event_id = event.event_id();
        assert!(handler.handle_event(Box::new(event)).await.is_err());
        assert!(ledger.begin(event_id).await.unwrap());
    }

    #[tokio::test]
    async fn ordered_requirement_rejects_unbound_authorization_event() {
        let ledger = Arc::new(InMemoryEventLedger::new());
        let fga = OpenFgaWriteClient::new(OpenFgaClientConfig {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1,
            store_id: "test-store".to_string(),
            authorization_model_id: None,
            api_token: None,
            cache_ttl_seconds: Some(0),
        })
        .expect("dummy fga");
        let handler = SyncEventHandler::new(vec![], ledger, fga);
        let event_id = Uuid::new_v4();
        let err = handler
            .reject_unbound_authorization(event_id, "member_joined", &serde_json::json!({}))
            .await
            .expect_err("must fail closed without ordered journal");
        assert!(err.to_string().contains("JOURNAL_UNAVAILABLE"));
    }
}
