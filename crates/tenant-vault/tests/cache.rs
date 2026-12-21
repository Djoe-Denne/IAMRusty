//! The synthetic authority owns independent records. The cache and AEAD are real.
use std::{
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use tenant_vault::{
    CacheAuthority, DataKey, DekCache, KeyIdentity, RecordId, Sealed, TenantAuthority, VaultError,
    VerifiedTenantCap,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const TTL: Duration = Duration::from_secs(60);

struct Read {
    actor: &'static str,
    slot: usize,
}

struct State {
    records: Vec<KeyIdentity<'static>>,
    reader: &'static str,
    loads: usize,
    checks: usize,
    load_unavailable: bool,
    pause: Option<Pause>,
    before_release: Option<Pause>,
}

struct Pause {
    entered: mpsc::Sender<()>,
    proceed: mpsc::Receiver<()>,
}

impl Pause {
    fn new() -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, ready) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        (Self { entered, proceed }, ready, resume)
    }

    fn wait(self) {
        self.entered.send(()).unwrap();
        self.proceed.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[derive(Clone)]
struct Source {
    owner: Uuid,
    state: Arc<Mutex<State>>,
}

impl TenantAuthority for Source {
    fn current_owner(&self) -> Option<Uuid> {
        Some(self.owner)
    }
}

fn key(slot: usize) -> DataKey {
    Zeroizing::new([u8::try_from(slot + 1).unwrap(); 32])
}

impl CacheAuthority for Source {
    type Request = Read;

    fn with_current<T>(
        &self,
        request: &Read,
        use_current: impl FnOnce(KeyIdentity<'_>) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        let mut state = self.state.lock().unwrap();
        state.checks += 1;
        if request.actor != state.reader {
            return Err(VaultError::Denied);
        }
        let result = use_current(state.records[request.slot]);
        let pause = state.before_release.take();
        drop(state);
        if let Some(pause) = pause {
            pause.wait();
        }
        result
    }

    fn unwrap(
        &self,
        request: &Read,
        identity: KeyIdentity<'_>,
        context: &[u8; 32],
    ) -> Result<DataKey, VaultError> {
        let pause = {
            let mut state = self.state.lock().unwrap();
            state.loads += 1;
            assert!(identity == state.records[request.slot]);
            if state.load_unavailable {
                return Err(VaultError::Unavailable);
            }
            let binding = VerifiedTenantCap::verify(self, self.owner)?.bind(identity.record)?;
            assert_eq!(binding.context(), context);
            state.pause.take()
        };
        if let Some(pause) = pause {
            pause.wait();
        }
        Ok(key(request.slot))
    }
}

impl Source {
    fn new() -> Self {
        let owner = Uuid::new_v4();
        let records = (0..3)
            .map(|_| KeyIdentity {
                record: RecordId {
                    organization: owner,
                    object: Uuid::new_v4(),
                    record: Uuid::new_v4(),
                    reference: Uuid::from_bytes([4; 16]),
                    purpose: "message",
                    revision: 1,
                },
                provider_fingerprint: [5; 32],
                provider_generation: 1,
                custody_generation: 2,
                version: 3,
                wrapped: b"synthetic wrapping reference",
            })
            .collect();
        Self {
            owner,
            state: Arc::new(Mutex::new(State {
                records,
                reader: "issuer-a/reader",
                checks: 0,
                loads: 0,
                load_unavailable: false,
                pause: None,
                before_release: None,
            })),
        }
    }

    fn identity(&self, slot: usize) -> KeyIdentity<'static> {
        self.state.lock().unwrap().records[slot]
    }

    fn seal(&self, slot: usize) -> Sealed {
        VerifiedTenantCap::verify(self, self.owner)
            .unwrap()
            .bind(self.identity(slot).record)
            .unwrap()
            .seal(&key(slot), b"synthetic")
            .unwrap()
    }

    fn loads(&self) -> usize {
        self.state.lock().unwrap().loads
    }
}

const fn read(slot: usize) -> Read {
    Read {
        actor: "issuer-a/reader",
        slot,
    }
}

fn open(cache: &DekCache<Source>, request: &Read, id: KeyIdentity<'_>, sealed: &Sealed) -> bool {
    matches!(
        cache.open(request, id, &sealed.nonce, &sealed.ciphertext),
        Ok(clear) if clear.as_slice() == b"synthetic"
    )
}

#[tokio::test(start_paused = true)]
async fn every_hit_requires_current_permission_even_for_queued_work() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 2, TTL).unwrap();
    let id = source.identity(0);
    let sealed = source.seal(0);
    let queued = read(0);
    assert!(open(&cache, &queued, id, &sealed));
    let checks = source.state.lock().unwrap().checks;
    assert!(open(&cache, &queued, id, &sealed));
    assert!(source.state.lock().unwrap().checks > checks);
    assert_eq!(source.loads(), 1);
    source.state.lock().unwrap().reader = "issuer-b/reader";
    assert!(matches!(
        cache.open(&queued, id, &sealed.nonce, &sealed.ciphertext),
        Err(VaultError::Denied)
    ));
    assert_eq!(source.loads(), 1);
    let other = Read {
        actor: "issuer-b/reader",
        slot: 0,
    };
    assert!(open(&cache, &other, id, &sealed));
    assert_eq!(source.loads(), 2, "denial retired the previous DEK");
    cache.invalidate();
    assert!(open(&cache, &other, id, &sealed));
    assert_eq!(source.loads(), 3);
}

#[tokio::test(start_paused = true)]
async fn stale_or_foreign_rows_are_refused_before_any_new_unwrap() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 2, TTL).unwrap();
    let id = source.identity(0);
    let sealed = source.seal(0);
    let other = Uuid::new_v4();
    for changed in [
        KeyIdentity {
            provider_generation: 2,
            ..id
        },
        KeyIdentity {
            custody_generation: 3,
            ..id
        },
        KeyIdentity { version: 4, ..id },
        KeyIdentity {
            provider_fingerprint: [9; 32],
            ..id
        },
        KeyIdentity {
            wrapped: b"other wrapping reference",
            ..id
        },
        KeyIdentity {
            record: RecordId {
                organization: other,
                ..id.record
            },
            ..id
        },
        KeyIdentity {
            record: RecordId {
                purpose: "draft",
                ..id.record
            },
            ..id
        },
        KeyIdentity {
            record: RecordId {
                revision: 2,
                ..id.record
            },
            ..id
        },
        source.identity(1),
    ] {
        source.state.lock().unwrap().records[0] = id;
        assert!(open(&cache, &read(0), id, &sealed));
        let loads = source.loads();
        source.state.lock().unwrap().records[0] = changed;
        assert!(cache
            .open(&read(0), id, &sealed.nonce, &sealed.ciphertext)
            .is_err());
        assert_eq!(source.loads(), loads);
    }
    let foreign = Source::new();
    let presented = foreign.identity(0);
    source.state.lock().unwrap().records[0] = presented;
    let loads = source.loads();
    let foreign_data = foreign.seal(0);
    assert!(matches!(
        cache.open(
            &read(0),
            presented,
            &foreign_data.nonce,
            &foreign_data.ciphertext
        ),
        Err(VaultError::Denied)
    ));
    assert_eq!(source.loads(), loads, "the owner is fixed at creation");
}

#[tokio::test(start_paused = true)]
async fn a_new_generation_version_or_wrapping_never_hits_an_older_entry() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 2, TTL).unwrap();
    let sealed = source.seal(0);
    let id = source.identity(0);
    let replaced = KeyIdentity {
        provider_fingerprint: [6; 32],
        ..id
    };
    let advanced = KeyIdentity {
        provider_generation: 2,
        ..replaced
    };
    let restored = KeyIdentity {
        custody_generation: 3,
        ..advanced
    };
    let rotated = KeyIdentity {
        version: 4,
        ..restored
    };
    let rewrapped = KeyIdentity {
        wrapped: b"rotated wrapping",
        ..rotated
    };
    for identity in [id, replaced, advanced, restored, rotated, rewrapped] {
        source.state.lock().unwrap().records[0] = identity;
        let before = source.loads();
        assert!(open(&cache, &read(0), identity, &sealed));
        assert_eq!(source.loads(), before + 1);
    }
}

#[tokio::test]
async fn a_failed_reload_after_rotation_never_falls_back_to_the_warm_key() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 1, TTL).unwrap();
    let sealed = source.seal(0);
    assert!(open(&cache, &read(0), source.identity(0), &sealed));
    {
        let mut state = source.state.lock().unwrap();
        state.records[0].version += 1;
        state.load_unavailable = true;
    }
    let rotated = source.identity(0);
    assert!(matches!(
        cache.open(&read(0), rotated, &sealed.nonce, &sealed.ciphertext),
        Err(VaultError::Unavailable)
    ));
    source.state.lock().unwrap().load_unavailable = false;
    assert!(open(&cache, &read(0), rotated, &sealed));
    assert_eq!(source.loads(), 3);
}

#[tokio::test(start_paused = true)]
async fn lru_hits_do_not_slide_the_expiration_deadline() {
    let source = Source::new();
    for (size, ttl) in [
        (0, TTL),
        (usize::MAX, TTL),
        (1, Duration::ZERO),
        (1, TTL + Duration::from_nanos(1)),
    ] {
        assert!(DekCache::new(source.clone(), size, ttl).is_err());
    }
    let cache = DekCache::new(source.clone(), 2, TTL).unwrap();
    let sealed = [source.seal(0), source.seal(1), source.seal(2)];
    let access = |slot| {
        assert!(open(
            &cache,
            &read(slot),
            source.identity(slot),
            &sealed[slot]
        ));
    };
    for next in [0, 1, 0, 2, 0] {
        access(next);
    }
    assert_eq!(source.loads(), 3);
    access(1);
    assert_eq!(source.loads(), 4, "slot one was least recently used");
    tokio::time::advance(Duration::from_secs(59)).await;
    access(0);
    assert_eq!(source.loads(), 4);
    tokio::time::advance(Duration::from_secs(1)).await;
    access(0);
    assert_eq!(source.loads(), 5);
}

#[tokio::test]
async fn late_unwrap_cannot_publish_across_withdrawal_or_a_changed_generation() {
    for event in [true, false] {
        let source = Source::new();
        let (pause, entered, resume) = Pause::new();
        source.state.lock().unwrap().pause = Some(pause);
        let cache = DekCache::new(source.clone(), 1, TTL).unwrap();
        let id = source.identity(0);
        let sealed = source.seal(0);
        std::thread::scope(|scope| {
            let pending =
                scope.spawn(|| cache.open(&read(0), id, &sealed.nonce, &sealed.ciphertext));
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            if event {
                cache.invalidate();
                // A fresh load can finish first. The late error must not
                // destroy this newer epoch's independently authorized entry.
                assert!(open(&cache, &read(0), id, &sealed));
            } else {
                source.state.lock().unwrap().records[0].provider_generation += 1;
            }
            resume.send(()).unwrap();
            assert!(matches!(pending.join().unwrap(), Err(VaultError::Stale)));
        });
        assert!(open(&cache, &read(0), source.identity(0), &sealed));
        assert_eq!(source.loads(), 2, "only the fresh entry may remain");
    }
}

#[tokio::test]
async fn invalidation_fences_an_already_authenticated_hit_before_release() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 1, TTL).unwrap();
    let id = source.identity(0);
    let sealed = source.seal(0);
    assert!(open(&cache, &read(0), id, &sealed));
    let (pause, entered, resume) = Pause::new();
    source.state.lock().unwrap().before_release = Some(pause);
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| cache.open(&read(0), id, &sealed.nonce, &sealed.ciphertext));
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        cache.invalidate();
        resume.send(()).unwrap();
        assert!(matches!(pending.join().unwrap(), Err(VaultError::Stale)));
    });
    assert_eq!(source.loads(), 1);
}

#[tokio::test]
async fn a_hit_still_authenticates_the_payload_and_retires_failed_material() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 1, TTL).unwrap();
    let id = source.identity(0);
    let sealed = source.seal(0);
    assert!(open(&cache, &read(0), id, &sealed));
    let mut changed = sealed.ciphertext.clone();
    changed[0] ^= 1;
    assert!(matches!(
        cache.open(&read(0), id, &sealed.nonce, &changed),
        Err(VaultError::Integrity)
    ));
    assert_eq!(source.loads(), 1);
    assert!(open(&cache, &read(0), id, &sealed));
    assert_eq!(source.loads(), 2);
}

#[tokio::test]
async fn incomplete_current_version_information_never_reaches_a_loader() {
    let source = Source::new();
    let cache = DekCache::new(source.clone(), 1, TTL).unwrap();
    let id = source.identity(0);
    let sealed = source.seal(0);
    for incomplete in [
        KeyIdentity {
            provider_generation: 0,
            ..id
        },
        KeyIdentity {
            custody_generation: 0,
            ..id
        },
        KeyIdentity { version: 0, ..id },
        KeyIdentity { wrapped: &[], ..id },
        KeyIdentity {
            wrapped: &[0; 1025],
            ..id
        },
    ] {
        source.state.lock().unwrap().records[0] = incomplete;
        assert!(matches!(
            cache.open(&read(0), incomplete, &sealed.nonce, &sealed.ciphertext),
            Err(VaultError::Stale)
        ));
    }
    assert_eq!(source.loads(), 0);
}

#[tokio::test]
async fn identical_record_ids_in_two_tenants_do_not_share_context_or_eviction() {
    let a = Source::new();
    let b = Source::new();
    let a_id = a.identity(0);
    let b_id = KeyIdentity {
        record: RecordId {
            organization: b.owner,
            ..a_id.record
        },
        ..a_id
    };
    b.state.lock().unwrap().records[0] = b_id;
    let a_data = a.seal(0);
    let b_data = b.seal(0);
    let left = DekCache::new(a.clone(), 1, TTL).unwrap();
    let right = DekCache::new(b.clone(), 1, TTL).unwrap();
    assert!(open(&left, &read(0), a_id, &a_data));
    assert!(open(&right, &read(0), b_id, &b_data));
    // Both fixtures deliberately return the same synthetic key bytes.
    assert!(matches!(
        left.open(&read(0), a_id, &b_data.nonce, &b_data.ciphertext),
        Err(VaultError::Integrity)
    ));
    left.invalidate();
    assert!(open(&right, &read(0), b_id, &b_data));
    assert_eq!(b.loads(), 1);
    assert_eq!(a.loads(), 1);
}
