//! Immediate custody withdrawal & rotation DEK cache eviction bus (STORY-040.03 / ADR 0511 Pillar 4b).
//!
//! Subscribes per-organization [`crate::DekCache`] invalidation callbacks to
//! `CUSTODY_INVALIDATION_CHANNEL` events (published over Redis Pub/Sub on
//! `STORY-035.01` withdrawal or key rotation) so cached zeroized DEKs are
//! purged in `< 50 ms` without introducing any global tenant key map.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use uuid::Uuid;

/// Redis Pub/Sub channel carrying organization custody withdrawal and rotation events.
pub const CUSTODY_INVALIDATION_CHANNEL: &str = "oodhive:custody:invalidation:v1";

/// Reason an organization's cached DEKs must be evicted immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidationReason {
    /// Organization withdrew external KMS custody (`STORY-035.01`).
    Withdrawal,
    /// Organization rotated its active wrapping key version.
    KeyRotation,
    /// Upstream custody provider credentials were revoked or replaced.
    ProviderRevoked,
}

impl InvalidationReason {
    /// Parse canonical wire reason string.
    #[must_use]
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "withdrawal" => Some(Self::Withdrawal),
            "key_rotation" => Some(Self::KeyRotation),
            "provider_revoked" => Some(Self::ProviderRevoked),
            _ => None,
        }
    }

    /// Canonical wire string emitted over `CUSTODY_INVALIDATION_CHANNEL`.
    #[must_use]
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Withdrawal => "withdrawal",
            Self::KeyRotation => "key_rotation",
            Self::ProviderRevoked => "provider_revoked",
        }
    }
}

/// Wire payload broadcast on [`CUSTODY_INVALIDATION_CHANNEL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustodyInvalidationEvent {
    pub organization_id: Uuid,
    pub reason: InvalidationReason,
    pub custody_generation: u64,
}

impl CustodyInvalidationEvent {
    /// Encode to canonical compact JSON for Redis Pub/Sub publication.
    #[must_use]
    pub fn to_json(self) -> String {
        serde_json::json!({
            "organization_id": self.organization_id.to_string(),
            "reason": self.reason.as_wire(),
            "custody_generation": self.custody_generation,
        })
        .to_string()
    }

    /// Decode a strict JSON payload received from Redis Pub/Sub.
    #[must_use]
    pub fn from_json(payload: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(payload).ok()?;
        let obj = value.as_object()?;
        if obj.len() != 3 {
            return None;
        }
        let organization_id = Uuid::parse_str(obj.get("organization_id")?.as_str()?).ok()?;
        if organization_id.is_nil() {
            return None;
        }
        let reason = InvalidationReason::from_wire(obj.get("reason")?.as_str()?)?;
        let custody_generation = obj.get("custody_generation")?.as_u64()?;
        Some(Self {
            organization_id,
            reason,
            custody_generation,
        })
    }
}

/// Shared invalidation callback type stored weakly by [`DekEvictionBus`].
pub type EvictionCallback = dyn Fn() + Send + Sync;

/// Weak-reference fan-out dispatching immediate cache invalidation callbacks per organization.
/// Holds zero key material and zero strong references to any [`crate::DekCache`].
#[derive(Default)]
pub struct DekEvictionBus {
    listeners: Mutex<HashMap<Uuid, Vec<Weak<EvictionCallback>>>>,
}

impl DekEvictionBus {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a weak invalidation callback for `organization_id`.
    /// Callers retain the returned `Arc` on their cache handle; dropping the cache
    /// automatically unregisters it on the next dispatch.
    pub fn register(&self, organization_id: Uuid, callback: &Arc<EvictionCallback>) {
        if organization_id.is_nil() {
            return;
        }
        let mut map = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let list = map.entry(organization_id).or_default();
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(callback));
        drop(map);
    }

    /// Dispatch a parsed [`CustodyInvalidationEvent`] immediately, returning how many
    /// active caches for that organization were invalidated.
    #[must_use]
    pub fn dispatch(&self, event: CustodyInvalidationEvent) -> usize {
        let callbacks: Vec<Arc<EvictionCallback>> = {
            let mut map = self
                .listeners
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(list) = map.get_mut(&event.organization_id) else {
                return 0;
            };
            let mut live = Vec::with_capacity(list.len());
            list.retain(|weak| {
                weak.upgrade().is_some_and(|strong| {
                    live.push(strong);
                    true
                })
            });
            if list.is_empty() {
                map.remove(&event.organization_id);
            }
            live
        };
        let count = callbacks.len();
        for cb in callbacks {
            cb();
        }
        count
    }

    /// Decode a raw Redis Pub/Sub payload and dispatch immediately.
    /// Returns `None` if the payload is malformed (fail-closed without panicking).
    #[must_use]
    pub fn dispatch_wire_message(&self, payload: &str) -> Option<usize> {
        let event = CustodyInvalidationEvent::from_json(payload)?;
        Some(self.dispatch(event))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CustodyInvalidationEvent, DekEvictionBus, InvalidationReason, CUSTODY_INVALIDATION_CHANNEL,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn dispatches_eviction_only_to_matching_org_and_prunes_dropped_caches() {
        assert_eq!(
            CUSTODY_INVALIDATION_CHANNEL,
            "oodhive:custody:invalidation:v1"
        );
        let bus = DekEvictionBus::new();
        let org_alpha = Uuid::new_v4();
        let org_beta = Uuid::new_v4();

        let alpha_hits = Arc::new(AtomicUsize::new(0));
        let beta_hits = Arc::new(AtomicUsize::new(0));
        let alpha_ref = Arc::clone(&alpha_hits);
        let beta_ref = Arc::clone(&beta_hits);

        let cb_alpha: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            alpha_ref.fetch_add(1, Ordering::SeqCst);
        });
        let cb_beta: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            beta_ref.fetch_add(1, Ordering::SeqCst);
        });
        bus.register(Uuid::nil(), &cb_alpha);
        bus.register(org_alpha, &cb_alpha);
        bus.register(org_beta, &cb_beta);

        let event = CustodyInvalidationEvent {
            organization_id: org_alpha,
            reason: InvalidationReason::Withdrawal,
            custody_generation: 7,
        };
        let wire = event.to_json();
        assert_eq!(CustodyInvalidationEvent::from_json(&wire), Some(event));
        assert_eq!(bus.dispatch_wire_message(&wire), Some(1));
        assert_eq!(alpha_hits.load(Ordering::SeqCst), 1);
        assert_eq!(beta_hits.load(Ordering::SeqCst), 0);

        // Malformed wire payloads are ignored safely.
        assert_eq!(bus.dispatch_wire_message("{\"bad\":true}"), None);
        assert_eq!(
            InvalidationReason::from_wire("key_rotation"),
            Some(InvalidationReason::KeyRotation)
        );
        assert_eq!(
            InvalidationReason::from_wire("provider_revoked"),
            Some(InvalidationReason::ProviderRevoked)
        );

        // Dropping org_alpha's cache handle automatically prunes the listener.
        drop(cb_alpha);
        assert_eq!(bus.dispatch(event), 0);
        assert_eq!(
            bus.dispatch(CustodyInvalidationEvent {
                organization_id: org_beta,
                reason: InvalidationReason::KeyRotation,
                custody_generation: 8,
            }),
            1
        );
        assert_eq!(beta_hits.load(Ordering::SeqCst), 1);
    }
}
