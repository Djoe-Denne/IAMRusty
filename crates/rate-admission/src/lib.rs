//! Shared fixed-window admission. Each decision is one atomic Redis operation.
//! Inputs are supplied by the adapter that established their authority.

mod policy;
mod redis_store;

#[cfg(any(test, feature = "test-fixtures"))]
mod fixture;
#[cfg(test)]
mod tests;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{net::IpAddr, sync::Arc};
use uuid::Uuid;

pub use policy::{Operation, OperationPolicy, Service, SourcePolicy};

/// Alias for resource services whose lexical guard reserves `admission` for package admission.
pub type Budget = Admission;

/// A refusal never carries transport, key or identity data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Exhaustion with a positive, bounded retry delay in seconds.
    Exhausted(u32),
    /// The required quota could not be established.
    Unavailable,
}

/// Cloneable service client. Clones reuse the same authenticated connection.
#[derive(Clone)]
pub struct Admission {
    service: Service,
    policy: OperationPolicy,
    mac: Arc<Hmac<Sha256>>,
    store: Store,
}

#[derive(Clone)]
enum Store {
    Redis(Arc<redis_store::RedisStore>),
    #[cfg(any(test, feature = "test-fixtures"))]
    Fixture(Arc<fixture::Counters>),
    #[cfg(any(test, feature = "test-fixtures"))]
    Unavailable,
}

struct Counter {
    key: String,
    limit: u32,
}

impl Admission {
    /// Load the service-specific policy, TLS trust, ACL and digest material at boot.
    /// The connection is created on demand within the request deadline.
    ///
    /// # Errors
    /// Refuses missing or invalid settings. No plaintext or local fallback exists.
    pub fn from_env(service: Service) -> Result<Self, &'static str> {
        let policy = OperationPolicy::load(service)?;
        let (redis, key) = redis_store::RedisStore::load(service)?;
        let mac = Hmac::<Sha256>::new_from_slice(&key[..]).map_err(|_| "invalid admission key")?;
        Ok(Self {
            service,
            policy,
            mac: Arc::new(mac),
            store: Store::Redis(Arc::new(redis)),
        })
    }

    /// Service scope fixed by the composition root.
    #[must_use]
    pub const fn service(&self) -> Service {
        self.service
    }

    fn digest(&self, domain: &[u8], fields: &[&[u8]]) -> [u8; 32] {
        let mut mac = self.mac.as_ref().clone();
        mac.update(domain);
        for field in fields {
            // Use one field encoding across 32- and 64-bit replicas.
            mac.update(&(field.len() as u64).to_be_bytes());
            mac.update(field);
        }
        mac.finalize().into_bytes().into()
    }

    fn counter(&self, domain: &[u8], fields: &[&[u8]], limit: u32) -> Counter {
        let digest = hex::encode(self.digest(domain, fields));
        Counter {
            // All keys of a multi-counter decision use the same Redis hash slot.
            key: format!("admission:v1:{{{}}}:{digest}", self.service.name()),
            limit,
        }
    }

    /// Pseudonymize a normalized IAM identifier consistently across replicas.
    #[must_use]
    pub fn account_digest(&self, namespace: &str, normalized: &str) -> [u8; 32] {
        self.digest(
            b"identifier",
            &[namespace.as_bytes(), normalized.as_bytes()],
        )
    }

    /// Atomically debit the address, network and optional normalized IAM account.
    /// An anonymous Hive preview may charge only its verified transport source.
    ///
    /// # Errors
    /// Returns exhaustion or unavailability before permitting any authentication work.
    pub async fn anonymous(
        &self,
        source: IpAddr,
        policy: SourcePolicy,
        account: Option<[u8; 32]>,
    ) -> Result<(), Refusal> {
        self.source(source, policy, account, false).await
    }

    /// Debit the independent pending-challenge budget on both network dimensions.
    ///
    /// # Errors
    /// Returns exhaustion or unavailability before challenge issuance.
    pub async fn anonymous_challenge(
        &self,
        source: IpAddr,
        policy: SourcePolicy,
    ) -> Result<(), Refusal> {
        self.source(source, policy, None, true).await
    }

    async fn source(
        &self,
        source: IpAddr,
        policy: SourcePolicy,
        account: Option<[u8; 32]>,
        challenge: bool,
    ) -> Result<(), Refusal> {
        let preview = self.service == Service::Hive && !challenge && account.is_none();
        if (self.service != Service::Iam && !preview) || !policy.valid() {
            return Err(Refusal::Unavailable);
        }
        let counters = self.source_counters(source, policy, account, challenge);
        self.charge(&counters, policy.window_seconds).await
    }

    fn source_counters(
        &self,
        source: IpAddr,
        policy: SourcePolicy,
        account: Option<[u8; 32]>,
        challenge: bool,
    ) -> Vec<Counter> {
        let addr = source.to_canonical();
        let bytes = match addr {
            IpAddr::V4(ip) => ip.to_ipv6_mapped().octets(),
            IpAddr::V6(ip) => ip.octets(),
        };
        let subnet = match addr {
            IpAddr::V4(_) => &bytes[12..15],
            IpAddr::V6(_) => &bytes[..8],
        };
        let kind: &[u8] = if challenge { b"challenge" } else { b"auth" };
        let mut counters = Vec::with_capacity(3);
        counters.push(self.counter(b"address", &[kind, &bytes], policy.source_limit));
        counters.push(self.counter(b"network", &[kind, subnet], policy.subnet_limit));
        if let Some(id) = account {
            counters.push(self.counter(b"account", &[&id], policy.account_limit));
        }
        counters
    }

    /// Limit challenge issuance independently of the unproven principal.
    ///
    /// # Errors
    /// Returns exhaustion or unavailability. This never grants access.
    pub async fn session_challenge(&self, digest: &[u8; 32]) -> Result<(), Refusal> {
        if !matches!(self.service, Service::ExtAuthz | Service::Iam) {
            return Err(Refusal::Unavailable);
        }
        let count = self.counter(b"session-challenge", &[digest], self.policy.challenge_limit);
        self.charge(&[count], self.policy.window_seconds).await
    }

    /// Apply the verified Check principal's operation budget.
    ///
    /// # Errors
    /// Refuses invalid authority, exhaustion and indeterminate decisions.
    pub async fn principal(
        &self,
        issuer: &str,
        subject: Uuid,
        operation: Operation,
    ) -> Result<(), Refusal> {
        if self.service != Service::ExtAuthz || !valid_issuer(issuer) {
            return Err(Refusal::Unavailable);
        }
        self.operation(operation, &[issuer.as_bytes(), subject.as_bytes()])
            .await
    }

    /// Apply the existing sensitive IAM mutation cap to a verified platform principal.
    ///
    /// # Errors
    /// Refuses invalid authority, exhaustion and indeterminate decisions.
    pub async fn account(
        &self,
        issuer: &str,
        subject: Uuid,
        limit: u32,
        window_seconds: u64,
    ) -> Result<(), Refusal> {
        if self.service != Service::Iam || !valid_issuer(issuer) {
            return Err(Refusal::Unavailable);
        }
        let count = self.counter(b"mutation", &[issuer.as_bytes(), subject.as_bytes()], limit);
        self.charge(&[count], window_seconds).await
    }

    /// Debit the organization resolved by the owning service from its resource.
    /// Call only after authority and membership checks, never with a request hint.
    ///
    /// # Errors
    /// Refuses the wrong service, absent ownership, exhaustion and unavailable state.
    pub async fn organization(&self, id: Uuid, operation: Operation) -> Result<(), Refusal> {
        if !matches!(self.service, Service::Hive | Service::Manifesto) || id.is_nil() {
            return Err(Refusal::Unavailable);
        }
        self.operation(operation, &[id.as_bytes()]).await
    }

    async fn operation(&self, operation: Operation, fields: &[&[u8]]) -> Result<(), Refusal> {
        let domain: &[u8] = match operation {
            Operation::Read => b"read",
            Operation::Write => b"write",
        };
        let count = self.counter(domain, fields, self.policy.limit(operation));
        self.charge(&[count], self.policy.window_seconds).await
    }

    async fn charge(&self, counters: &[Counter], seconds: u64) -> Result<(), Refusal> {
        if !(1..=3600).contains(&seconds)
            || !(1..=3).contains(&counters.len())
            || counters.iter().any(|counter| counter.limit == 0)
        {
            return Err(Refusal::Unavailable);
        }
        match &self.store {
            Store::Redis(store) => store.charge(counters, seconds).await,
            #[cfg(any(test, feature = "test-fixtures"))]
            Store::Fixture(store) => store.charge(counters, seconds),
            #[cfg(any(test, feature = "test-fixtures"))]
            Store::Unavailable => Err(Refusal::Unavailable),
        }
    }
}

fn valid_issuer(issuer: &str) -> bool {
    (1..=256).contains(&issuer.len()) && !issuer.chars().any(char::is_whitespace)
}
