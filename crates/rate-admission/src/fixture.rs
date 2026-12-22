//! In-memory test double. Never selected by production configuration.

use super::{Admission, Counter, OperationPolicy, Refusal, Service, Store};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Default)]
pub struct Counters(Mutex<HashMap<String, (Instant, u32)>>);

impl Counters {
    pub fn charge(&self, counters: &[Counter], seconds: u64) -> Result<(), Refusal> {
        let mut values = self.0.lock().map_err(|_| Refusal::Unavailable)?;
        let now = Instant::now();
        values.retain(|_, (expiry, _)| *expiry > now);
        let retry = counters
            .iter()
            .filter_map(|counter| {
                let (expiry, n) = values.get(&counter.key)?;
                (*n >= counter.limit).then(|| (*expiry - now).as_millis())
            })
            .max();
        if let Some(ms) = retry {
            let retry = ms.div_ceil(1000).clamp(1, 60);
            return Err(Refusal::Exhausted(u32::try_from(retry).unwrap_or(60)));
        }
        for counter in counters {
            let entry = values
                .entry(counter.key.clone())
                .or_insert_with(|| (now + Duration::from_secs(seconds), 0));
            entry.1 += 1;
        }
        drop(values);
        Ok(())
    }
}

impl Admission {
    /// Create a synthetic atomic store. Clone this client to share the store in a test.
    #[must_use]
    pub fn fixture(service: Service, policy: OperationPolicy) -> Self {
        let mut key = [0_u8; 64];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let mac = Hmac::<Sha256>::new(&key.into());
        Self {
            service,
            policy,
            mac: Arc::new(mac),
            store: Store::Fixture(Arc::new(Counters::default())),
        }
    }

    /// Exercise an unavailable required budget with no network activity.
    #[must_use]
    pub fn unavailable_fixture(service: Service) -> Self {
        let mut client = Self::fixture(service, OperationPolicy::default());
        client.store = Store::Unavailable;
        client
    }
}
