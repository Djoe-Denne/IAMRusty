//! Service-authorized organization isolation. The owning service resolves the
//! resource and checks the caller. This crate has no session or transport API.
//! See `docs/contracts/tenant-vault.md` for the provider and database assumptions.
mod cache;
pub mod eviction;
mod formal_proofs;
mod record;
mod transaction;

pub use cache::{CacheAuthority, DekCache, KeyIdentity};
pub use eviction::{
    CustodyInvalidationEvent, DekEvictionBus, InvalidationReason, CUSTODY_INVALIDATION_CHANNEL,
};
pub use record::{BoundRecord, DataKey, RecordId, Sealed};
pub use transaction::ScopedTenantTxn;

use std::marker::PhantomData;
use uuid::Uuid;

/// Closed failure categories. No key, record contents or provider diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VaultError {
    /// The authority denied access or the caller supplied a different owner.
    Denied,
    /// The record, provider or version changed before use.
    Stale,
    /// Malformed binding, invalid envelope or failed authentication.
    Integrity,
    /// A size, lifetime or capacity was outside the supported range.
    Limit,
    /// The authoritative source or local cache is unavailable.
    Unavailable,
    /// The database could not establish or finish the requested scope.
    Storage,
}

/// Trust boundary implemented on a private, service-owned proof type. Resolve
/// the actual resource after admission. Never implement this on a request DTO.
pub trait TenantAuthority {
    /// Return the verified organization, or `None` for any missing evidence.
    fn current_owner(&self) -> Option<Uuid>;
}

/// Single-use organization binding, branded by its issuing service type.
/// It carries no reusable permission to load or use a cached key.
///
/// ```compile_fail
/// use tenant_vault::VerifiedTenantCap;
/// let claimed = uuid::Uuid::new_v4();
/// let cap = VerifiedTenantCap::verify(&claimed, claimed);
/// ```
#[must_use]
pub struct VerifiedTenantCap<A> {
    organization: Uuid,
    authority: PhantomData<fn(A) -> A>,
}

impl<A: TenantAuthority> VerifiedTenantCap<A> {
    /// Match the service's independently resolved organization to the claim.
    ///
    /// # Errors
    /// Returns `Denied` for missing, nil or conflicting owners.
    pub fn verify(authority: &A, claimed: Uuid) -> Result<Self, VaultError> {
        if claimed.is_nil() || authority.current_owner() != Some(claimed) {
            return Err(VaultError::Denied);
        }
        Ok(Self {
            organization: claimed,
            authority: PhantomData,
        })
    }
}
