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
pub use transaction::{
    enforce_process_postgres_role, enforce_runtime_postgres_role, format_uuid_array,
    inspect_postgres_role, set_org_scope, set_project_scope, set_rls_setting, PostgresRoleSecurity,
    ScopedTenantTxn, ScopedUserTxn,
};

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

/// Trust boundary implemented on a private, service-owned proof type for personal resources.
///
/// Covers user-owned records (`projects` with `owner_type = 'personal'` and
/// `notifications`). Never implement this trait on an unverified request DTO.
pub trait UserAuthority {
    /// Return the verified principal user id, or `None` for any missing evidence.
    fn current_user(&self) -> Option<Uuid>;
}

/// Single-use principal user binding, branded by its issuing service type.
///
/// ```compile_fail
/// use tenant_vault::VerifiedUserCap;
/// let claimed = uuid::Uuid::new_v4();
/// let cap = VerifiedUserCap::verify(&claimed, claimed);
/// ```
#[must_use]
pub struct VerifiedUserCap<A> {
    user: Uuid,
    authority: PhantomData<fn(A) -> A>,
}

impl<A: UserAuthority> VerifiedUserCap<A> {
    /// Match the service's independently verified user principal to the claim.
    ///
    /// # Errors
    /// Returns `Denied` for missing, nil, or conflicting user identities.
    pub fn verify(authority: &A, claimed: Uuid) -> Result<Self, VaultError> {
        if claimed.is_nil() || authority.current_user() != Some(claimed) {
            return Err(VaultError::Denied);
        }
        Ok(Self {
            user: claimed,
            authority: PhantomData,
        })
    }
}

#[cfg(test)]
mod user_cap_tests {
    use super::{UserAuthority, VaultError, VerifiedUserCap};
    use uuid::Uuid;

    struct StubUser(Option<Uuid>);
    impl UserAuthority for StubUser {
        fn current_user(&self) -> Option<Uuid> {
            self.0
        }
    }

    #[test]
    fn verified_user_cap_rejects_nil_missing_and_mismatched_identities() {
        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        assert_eq!(
            VerifiedUserCap::verify(&StubUser(Some(user_a)), Uuid::nil()).err(),
            Some(VaultError::Denied)
        );
        assert_eq!(
            VerifiedUserCap::verify(&StubUser(None), user_a).err(),
            Some(VaultError::Denied)
        );
        assert_eq!(
            VerifiedUserCap::verify(&StubUser(Some(user_b)), user_a).err(),
            Some(VaultError::Denied)
        );
        assert!(VerifiedUserCap::verify(&StubUser(Some(user_a)), user_a).is_ok());
    }
}
