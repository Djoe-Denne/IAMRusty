use super::{expire_idle, CacheAuthority, DekCache, Expiry, KeyIdentity, State};
use crate::{DataKey, RecordId, TenantAuthority, VaultError, VerifiedTenantCap};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroizing;

struct Authority {
    owner: Uuid,
    loads: AtomicUsize,
}

impl TenantAuthority for Authority {
    fn current_owner(&self) -> Option<Uuid> {
        Some(self.owner)
    }
}

impl CacheAuthority for Authority {
    type Request = KeyIdentity<'static>;

    fn with_current<T>(
        &self,
        request: &Self::Request,
        use_current: impl FnOnce(KeyIdentity<'_>) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        use_current(*request)
    }

    fn unwrap(
        &self,
        _: &Self::Request,
        _: KeyIdentity<'_>,
        _: &[u8; 32],
    ) -> Result<DataKey, VaultError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(Zeroizing::new([1; 32]))
    }
}

// The inner expiry future drops before this outer guard. Hold Tokio's
// completion notification until the caller has tried to repopulate the cache.
struct BeforeCompletion(mpsc::Sender<()>, mpsc::Receiver<()>);

impl Drop for BeforeCompletion {
    fn drop(&mut self) {
        let _ = self.0.send(());
        let _ = self.1.recv_timeout(Duration::from_secs(5));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_closes_admission_before_tokio_reports_completion() {
    let owner = Uuid::new_v4();
    let state = Arc::new(Mutex::new(State::default()));
    let wake = Arc::new(Notify::new());
    let worker = expire_idle(Expiry(Arc::downgrade(&state)), wake.clone());
    let (started, ready) = tokio::sync::oneshot::channel();
    let (retired, closing) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let expiry = tokio::spawn(async move {
        let _until_exit = BeforeCompletion(retired, resume);
        started.send(()).unwrap();
        worker.await;
    });
    ready.await.unwrap();
    let cache = DekCache {
        owner,
        state,
        wake,
        expiry,
        authority: Authority {
            owner,
            loads: AtomicUsize::new(0),
        },
        ttl: Duration::from_secs(60),
        capacity: 1,
    };
    let id = KeyIdentity {
        record: RecordId {
            organization: owner,
            object: Uuid::new_v4(),
            record: Uuid::new_v4(),
            reference: Uuid::new_v4(),
            purpose: "message",
            revision: 1,
        },
        provider_fingerprint: [2; 32],
        provider_generation: 1,
        custody_generation: 1,
        version: 1,
        wrapped: b"test-only",
    };
    let sealed = VerifiedTenantCap::verify(&cache.authority, owner)
        .unwrap()
        .bind(id.record)
        .unwrap()
        .seal(&Zeroizing::new([1; 32]), b"fixture")
        .unwrap();
    let open = || cache.open(&id, id, &sealed.nonce, &sealed.ciphertext);
    assert!(open().is_ok());
    assert_eq!(cache.state.lock().unwrap().entries.len(), 1);
    cache.expiry.abort();
    closing.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(cache.state.lock().unwrap().entries.is_empty());
    assert!(!cache.expiry.is_finished());
    assert!(matches!(open(), Err(VaultError::Unavailable)));
    cache.invalidate();
    assert!(matches!(open(), Err(VaultError::Unavailable)));
    assert_eq!(cache.authority.loads.load(Ordering::SeqCst), 1);
    assert!(cache.state.lock().unwrap().entries.is_empty());
    release.send(()).unwrap();
}

#[tokio::test]
async fn eviction_bus_immediately_purges_dek_cache_on_custody_withdrawal() {
    use crate::{CustodyInvalidationEvent, DekEvictionBus, InvalidationReason};
    let owner = Uuid::new_v4();
    let cache = DekCache::new(
        Authority {
            owner,
            loads: AtomicUsize::new(0),
        },
        4,
        Duration::from_secs(60),
    )
    .expect("cache");
    let bus = DekEvictionBus::new();
    let handle = cache.eviction_callback();
    bus.register(owner, &handle);

    let id = KeyIdentity {
        record: RecordId {
            organization: owner,
            object: Uuid::new_v4(),
            record: Uuid::new_v4(),
            reference: Uuid::new_v4(),
            purpose: "connector_secret",
            revision: 1,
        },
        provider_fingerprint: [3; 32],
        provider_generation: 1,
        custody_generation: 1,
        version: 1,
        wrapped: b"wrapped-dek",
    };
    let sealed = VerifiedTenantCap::verify(&cache.authority, owner)
        .expect("cap")
        .bind(id.record)
        .expect("bind")
        .seal(&Zeroizing::new([1; 32]), b"secret-connector-token")
        .expect("seal");
    assert!(cache
        .open(&id, id, &sealed.nonce, &sealed.ciphertext)
        .is_ok());
    assert_eq!(cache.state.lock().expect("lock").entries.len(), 1);

    let wire = CustodyInvalidationEvent {
        organization_id: owner,
        reason: InvalidationReason::Withdrawal,
        custody_generation: 2,
    }
    .to_json();
    assert_eq!(bus.dispatch_wire_message(&wire), Some(1));
    assert!(cache.state.lock().expect("lock").entries.is_empty());
}
