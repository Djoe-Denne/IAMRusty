//! Explicitly qualified providers only. One cache has one immutable organization
//! and one authority. The only successful read result is authenticated plaintext.
use crate::{DataKey, RecordId, TenantAuthority, VaultError, VerifiedTenantCap};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use tokio::{runtime::Handle, sync::Notify, task::JoinHandle, time::Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_ENTRIES: usize = 256;
const MAX_TTL: Duration = Duration::from_secs(60);

/// Metadata to match against the independent live authority. Possessing this
/// value alone does not grant access. It is never stored as an authorization.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct KeyIdentity<'a> {
    /// Full immutable resource identity, including owner and purpose.
    pub record: RecordId<'a>,
    /// Identity of the provider and registered key location.
    pub provider_fingerprint: [u8; 32],
    /// Live, non-reused generation covering provider revocation and replacement.
    pub provider_generation: u64,
    /// Live service generation covering withdrawal and restoration.
    pub custody_generation: u64,
    /// Exact permitted wrapping version for this record.
    pub version: i32,
    /// Exact wrapped key associated with this immutable record.
    pub wrapped: &'a [u8],
}

/// Opt-in contract for a provider with freshness equivalent to online unwrap.
///
/// Implement only when current caller permission, ownership, custody and key
/// status can be fenced through the synchronous use. A TTL, event subscription
/// or previously successful provider call cannot supply this contract.
pub trait CacheAuthority: TenantAuthority {
    /// Service-owned operation input, including the authenticated principal.
    type Request;

    /// Resolve independently for this operation. Hold the authority's read
    /// fence through `use_current` and propagate its result. Do not retain it.
    ///
    /// # Errors
    /// Deny missing, stale, unavailable or withdrawn authority without running
    /// the callback. A lost fence must discard the result.
    fn with_current<T>(
        &self,
        request: &Self::Request,
        use_current: impl FnOnce(KeyIdentity<'_>) -> Result<T, VaultError>,
    ) -> Result<T, VaultError>;

    /// Perform an authorized, context-bound load on a miss, outside the cache
    /// lock. The vault checks the authority again before touching the payload.
    ///
    /// # Errors
    /// Refuse any unverifiable grant, wrapping context or key version.
    fn unwrap(
        &self,
        request: &Self::Request,
        identity: KeyIdentity<'_>,
        context: &[u8; 32],
    ) -> Result<DataKey, VaultError>;
}

#[derive(Eq, PartialEq)]
struct Index {
    owner: Uuid,
    record: Uuid,
    context: [u8; 32],
    provider: [u8; 32],
    generation: u64,
    custody: u64,
    version: i32,
    wrapping: [u8; 32],
}

impl Index {
    fn matches_generation(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.provider == other.provider
            && self.generation == other.generation
            && self.custody == other.custody
    }
}

struct Loaded {
    // LRU movement must only move the pointer, never copy the key bytes.
    key: Box<DataKey>,
    expires: Instant,
}

struct Entry {
    index: Index,
    loaded: Loaded,
}

#[derive(Default)]
struct State {
    // In-flight loads hold the previous allocation. A late completion cannot
    // match a later invalidation, even after an arbitrary number of changes.
    epoch: Arc<()>,
    entries: VecDeque<Entry>,
    // The expiry future is dropped before Tokio marks its handle finished.
    // Retirement must therefore be ordered by the same lock as publication.
    retired: bool,
}

impl State {
    fn invalidate(&mut self) {
        self.entries.clear();
        self.epoch = Arc::new(());
    }

    fn expire(&mut self, now: Instant) {
        self.entries.retain(|e| e.loaded.expires > now);
    }

    fn take(&mut self, index: &Index) -> Option<Loaded> {
        self.expire(Instant::now());
        self.entries.retain(|e| {
            e.index.matches_generation(index)
                && (e.index.record != index.record || &e.index == index)
        });
        let position = self.entries.iter().position(|e| &e.index == index)?;
        self.entries.remove(position).map(|entry| entry.loaded)
    }
}

struct Envelope<'a> {
    identity: KeyIdentity<'a>,
    nonce: &'a [u8],
    ciphertext: &'a [u8],
}

enum Attempt {
    Opened(Zeroizing<Vec<u8>>),
    Missing([u8; 32]),
}

/// Bounded LRU for one service-proven owner. There is no global tenant map,
/// raw key getter, public insertion API or default-enabled provider.
pub struct DekCache<A> {
    authority: A,
    owner: Uuid,
    capacity: usize,
    ttl: Duration,
    state: Arc<Mutex<State>>,
    wake: Arc<Notify>,
    expiry: JoinHandle<()>,
}

impl<A: CacheAuthority> DekCache<A> {
    /// Opt in on a time-enabled `Tokio` runtime. One idle-expiry task belongs
    /// to the cache and holds no key, authority or strong reference while idle.
    ///
    /// # Errors
    /// Requires a service owner, 1–256 entries, a positive TTL of at most
    /// 60 seconds and a running runtime.
    pub fn new(authority: A, capacity: usize, ttl: Duration) -> Result<Self, VaultError> {
        if !(1..=MAX_ENTRIES).contains(&capacity) || ttl.is_zero() || ttl > MAX_TTL {
            return Err(VaultError::Limit);
        }
        let owner = authority
            .current_owner()
            .filter(|org| !org.is_nil())
            .ok_or(VaultError::Denied)?;
        let runtime = Handle::try_current().map_err(|_| VaultError::Unavailable)?;
        let state = Arc::new(Mutex::new(State::default()));
        let wake = Arc::new(Notify::new());
        let expiry = runtime.spawn(expire_idle(Expiry(Arc::downgrade(&state)), wake.clone()));
        Ok(Self {
            authority,
            owner,
            capacity,
            ttl,
            state,
            wake,
            expiry,
        })
    }

    /// Evict this owner's keys and fence pending loads on rotation, withdrawal
    /// or loss of the provider's freshness guarantee.
    pub fn invalidate(&self) {
        self.invalidate_epoch(None);
    }

    /// Return a weak-backed invalidation callback suitable for [`crate::DekEvictionBus::register`].
    /// Dropping the [`DekCache`] leaves the callback inert without retaining keys or authority.
    #[must_use]
    pub fn eviction_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let weak_state = Arc::downgrade(&self.state);
        let wake = Arc::clone(&self.wake);
        Arc::new(move || {
            if let Some(state_arc) = weak_state.upgrade() {
                let mut state = state_arc.lock().unwrap_or_else(PoisonError::into_inner);
                if !state.retired {
                    state.invalidate();
                }
                drop(state);
                wake.notify_one();
            }
        })
    }

    fn invalidate_epoch(&self, observed: Option<&Arc<()>>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.retired || observed.is_some_and(|epoch| !Arc::ptr_eq(epoch, &state.epoch)) {
            return;
        }
        state.invalidate();
        drop(state);
        self.wake.notify_one();
    }

    /// Open exactly one record, including for previously queued work.
    ///
    /// # Errors
    /// Refuses unverified authority, stale or mismatched identities, failed
    /// loads, invalidation races and unauthenticated data. Errors retire keys.
    pub fn open(
        &self,
        request: &A::Request,
        identity: KeyIdentity<'_>,
        nonce: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let envelope = Envelope {
            identity,
            nonce,
            ciphertext,
        };
        let epoch = match self.lock() {
            Ok(state) => state.epoch.clone(),
            Err(error) => {
                self.invalidate();
                return Err(error);
            }
        };
        let result = self.try_open(request, &envelope, &epoch);
        if result.is_err() {
            self.invalidate_epoch(Some(&epoch));
        }
        result
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, VaultError> {
        let state = self.state.lock().map_err(|_| VaultError::Unavailable)?;
        if state.retired {
            return Err(VaultError::Unavailable);
        }
        Ok(state)
    }

    fn try_open(
        &self,
        request: &A::Request,
        envelope: &Envelope<'_>,
        epoch: &Arc<()>,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let clear = match self.attempt(request, envelope, epoch, None)? {
            Attempt::Opened(clear) => clear,
            Attempt::Missing(context) => {
                self.require_epoch(epoch)?;
                let key = self
                    .authority
                    .unwrap(request, envelope.identity, &context)?;
                let loaded = Loaded {
                    key: Box::new(key),
                    expires: Instant::now()
                        .checked_add(self.ttl)
                        .ok_or(VaultError::Limit)?,
                };
                let Attempt::Opened(clear) =
                    self.attempt(request, envelope, epoch, Some(loaded))?
                else {
                    return Err(VaultError::Stale);
                };
                clear
            }
        };
        // Also fence an event between the provider callback and release.
        self.require_epoch(epoch)?;
        Ok(clear)
    }

    fn require_epoch(&self, epoch: &Arc<()>) -> Result<(), VaultError> {
        if Arc::ptr_eq(epoch, &self.lock()?.epoch) {
            Ok(())
        } else {
            Err(VaultError::Stale)
        }
    }

    fn attempt(
        &self,
        request: &A::Request,
        envelope: &Envelope<'_>,
        epoch: &Arc<()>,
        loaded: Option<Loaded>,
    ) -> Result<Attempt, VaultError> {
        let cap = VerifiedTenantCap::verify(&self.authority, self.owner)?;
        self.authority.with_current(request, |current| {
            if current.provider_generation == 0
                || current.custody_generation == 0
                || current.version <= 0
                || !(1..=1024).contains(&current.wrapped.len())
                || current != envelope.identity
            {
                return Err(VaultError::Stale);
            }
            let binding = cap.bind(current.record)?;
            let index = Index {
                owner: binding.organization(),
                record: current.record.record,
                context: *binding.context(),
                provider: current.provider_fingerprint,
                generation: current.provider_generation,
                custody: current.custody_generation,
                version: current.version,
                wrapping: Sha256::digest(current.wrapped).into(),
            };
            let mut state = self.lock()?;
            if !Arc::ptr_eq(epoch, &state.epoch) {
                return Err(VaultError::Stale);
            }
            let Some(loaded) = state.take(&index).or(loaded) else {
                return Ok(Attempt::Missing(index.context));
            };
            if loaded.expires <= Instant::now() {
                return Err(VaultError::Stale);
            }
            let clear = binding.open(&loaded.key, envelope.nonce, envelope.ciphertext)?;
            if loaded.expires <= Instant::now() {
                return Err(VaultError::Stale);
            }
            if state.entries.len() == self.capacity {
                drop(state.entries.pop_front());
            }
            state.entries.push_back(Entry { index, loaded });
            drop(state);
            self.wake.notify_one();
            Ok(Attempt::Opened(clear))
        })
    }
}

impl<A> Drop for DekCache<A> {
    fn drop(&mut self) {
        self.expiry.abort();
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .clear();
    }
}

// A runtime can shut down before its caller releases the cache. Retire
// resident keys even if the task was cancelled before its first poll.
struct Expiry(Weak<Mutex<State>>);

impl Drop for Expiry {
    fn drop(&mut self) {
        if let Some(state) = self.0.upgrade() {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.retired = true;
            state.invalidate();
        }
    }
}

async fn expire_idle(expiry: Expiry, wake: Arc<Notify>) {
    loop {
        let next = {
            let Some(shared) = expiry.0.upgrade() else {
                return;
            };
            let mut state = shared.lock().unwrap_or_else(PoisonError::into_inner);
            state.expire(Instant::now());
            state.entries.iter().map(|e| e.loaded.expires).min()
        };
        if let Some(deadline) = next {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {}
                () = wake.notified() => {}
            }
        } else {
            wake.notified().await;
        }
    }
}

#[cfg(test)]
#[path = "cache_retirement_tests.rs"]
mod retirement_tests;

#[cfg(test)]
mod tests {
    use super::{expire_idle, Entry, Expiry, Index, Loaded, State};
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{sync::Notify, time::Instant};
    use uuid::Uuid;
    use zeroize::Zeroizing;

    fn populated() -> Arc<Mutex<State>> {
        let state = Arc::new(Mutex::new(State::default()));
        state.lock().unwrap().entries.push_back(Entry {
            index: Index {
                owner: Uuid::new_v4(),
                record: Uuid::new_v4(),
                context: [1; 32],
                provider: [2; 32],
                generation: 1,
                custody: 1,
                version: 1,
                wrapping: [3; 32],
            },
            loaded: Loaded {
                key: Box::new(Zeroizing::new([4; 32])),
                expires: Instant::now() + Duration::from_secs(1),
            },
        });
        state
    }

    #[tokio::test(start_paused = true)]
    async fn idle_expiry_releases_the_entry_without_another_access() {
        let state = populated();
        let wake = Arc::new(Notify::new());
        let task = tokio::spawn(expire_idle(Expiry(Arc::downgrade(&state)), wake.clone()));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(state.lock().unwrap().entries.is_empty());
        assert_eq!(Arc::strong_count(&state), 1);
        drop(state);
        wake.notify_one();
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn loss_of_the_expiry_task_fences_loads_and_retires_resident_keys() {
        let state = populated();
        let epoch = state.lock().unwrap().epoch.clone();
        let expiry = Expiry(Arc::downgrade(&state));
        let task = tokio::spawn(expire_idle(expiry, Arc::new(Notify::new())));
        task.abort();
        assert!(matches!(task.await, Err(error) if error.is_cancelled()));
        let remaining = state.lock().unwrap();
        assert!(remaining.entries.is_empty());
        assert!(!Arc::ptr_eq(&epoch, &remaining.epoch));
        drop(remaining);
    }
}
