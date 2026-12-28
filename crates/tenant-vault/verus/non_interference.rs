//! Deductive SMT non-interference proofs for `crates/tenant-vault` (STORY-040.07 / ADR 0511 Pillar 4.4).
//!
//! Verified by the real Verus SMT verifier (`verus --crate-type=lib crates/tenant-vault/verus/non_interference.rs`)
//! using Z3 in Linux CI (`supply-chain.yml` -> `formal-verification`) and guarded against vacuous proofs
//! by live negative mutation testing in `ops/ci/tenant_vault_proof.py`.

use vstd::prelude::*;

verus! {

pub enum VaultErr {
    Denied,
    Integrity,
    Storage,
}

pub struct TenantCap {
    pub organization: u128,
}

impl TenantCap {
    pub open spec fn wf(&self) -> bool {
        self.organization != 0u128
    }
}

pub struct UserCap {
    pub user: u128,
}

impl UserCap {
    pub open spec fn wf(&self) -> bool {
        self.user != 0u128
    }
}

pub struct RecordIdentity {
    pub organization: u128,
    pub object: u128,
    pub record: u128,
    pub reference: u128,
    pub revision: i64,
}

impl RecordIdentity {
    pub open spec fn valid_fields(&self) -> bool {
        self.object != 0u128
            && self.record != 0u128
            && self.reference != 0u128
            && self.revision >= 0i64
    }
}

pub struct BoundRecordState {
    pub cap_org: u128,
    pub aad_org: u128,
    pub object: u128,
    pub record: u128,
    pub reference: u128,
    pub revision: i64,
}

pub struct ScopedTxnState {
    pub cap_org: u128,
    pub installed_guc: Option<u128>,
}

pub struct DekCacheEntry {
    pub owner: u128,
    pub record: u128,
    pub provider_generation: u64,
    pub custody_generation: u64,
    pub epoch: u64,
}

/// Shared spec predicate for `VerifiedTenantCap::verify` admission.
pub open spec fn valid_tenant_cap_result(
    authority_owner: Option<u128>,
    claimed: u128,
    res: Result<TenantCap, VaultErr>,
) -> bool {
    match res {
        Ok(cap) => {
            cap.wf()
                && claimed != 0u128
                && authority_owner == Some(claimed)
                && cap.organization == claimed
        }
        Err(_) => claimed == 0u128 || authority_owner != Some(claimed),
    }
}

/// Shared spec predicate for `VerifiedUserCap::verify` admission.
pub open spec fn valid_user_cap_result(
    authority_user: Option<u128>,
    claimed: u128,
    res: Result<UserCap, VaultErr>,
) -> bool {
    match res {
        Ok(cap) => {
            cap.wf()
                && claimed != 0u128
                && authority_user == Some(claimed)
                && cap.user == claimed
        }
        Err(_) => claimed == 0u128 || authority_user != Some(claimed),
    }
}

/// Shared spec predicate: record binding under capability `cap` succeeds with `bound`.
pub open spec fn valid_bound_record(
    cap: TenantCap,
    id: RecordIdentity,
    bound: BoundRecordState,
) -> bool {
    cap.wf()
        && id.organization == cap.organization
        && id.valid_fields()
        && bound.cap_org == cap.organization
        && bound.aad_org == cap.organization
}

/// Shared spec predicate: transaction handle was constructed only after matching GUC readback.
pub open spec fn valid_scoped_txn(
    cap: TenantCap,
    echoed_guc: Option<u128>,
    txn: ScopedTxnState,
) -> bool {
    cap.wf()
        && echoed_guc == Some(cap.organization)
        && txn.cap_org == cap.organization
        && txn.installed_guc == Some(cap.organization)
}

/// Shared spec predicate for `DekCache` lookup admission and epoch fencing.
pub open spec fn dek_cache_admit_spec(
    cache_owner: u128,
    current_epoch: u64,
    entry: DekCacheEntry,
    req_org: u128,
    req_record: u128,
    req_provider_gen: u64,
    req_custody_gen: u64,
) -> bool {
    cache_owner != 0u128
        && req_org == cache_owner
        && entry.owner == cache_owner
        && entry.epoch == current_epoch
        && entry.record == req_record
        && entry.provider_generation == req_provider_gen
        && entry.custody_generation == req_custody_gen
}

/// Mirror of `VerifiedTenantCap::verify` (`crates/tenant-vault/src/lib.rs`).
pub fn verify_tenant_cap(
    authority_owner: Option<u128>,
    claimed: u128,
) -> (res: Result<TenantCap, VaultErr>)
    ensures
        valid_tenant_cap_result(authority_owner, claimed, res),
{
    if claimed == 0u128 {
        return Err(VaultErr::Denied);
    }
    match authority_owner {
        Some(owner) => {
            if owner == claimed {
                Ok(TenantCap { organization: claimed })
            } else {
                Err(VaultErr::Denied)
            }
        }
        None => Err(VaultErr::Denied),
    }
}

/// Mirror of `VerifiedUserCap::verify` (`crates/tenant-vault/src/lib.rs`).
pub fn verify_user_cap(
    authority_user: Option<u128>,
    claimed: u128,
) -> (res: Result<UserCap, VaultErr>)
    ensures
        valid_user_cap_result(authority_user, claimed, res),
{
    if claimed == 0u128 {
        return Err(VaultErr::Denied);
    }
    match authority_user {
        Some(user) => {
            if user == claimed {
                Ok(UserCap { user: claimed })
            } else {
                Err(VaultErr::Denied)
            }
        }
        None => Err(VaultErr::Denied),
    }
}

/// Mirror of `VerifiedTenantCap::bind` (`crates/tenant-vault/src/record.rs`).
pub fn bind_record(cap: TenantCap, id: RecordIdentity) -> (res: Result<BoundRecordState, VaultErr>)
    requires
        cap.wf(),
    ensures
        id.organization != cap.organization ==> (res is Err),
        match res {
            Ok(bound) => valid_bound_record(cap, id, bound),
            Err(VaultErr::Denied) => id.organization != cap.organization,
            Err(VaultErr::Integrity) => id.organization == cap.organization && !id.valid_fields(),
            Err(VaultErr::Storage) => false,
        },
{
    if cap.organization != id.organization {
        return Err(VaultErr::Denied);
    }
    if id.object == 0u128 || id.record == 0u128 || id.reference == 0u128 || id.revision < 0i64 {
        return Err(VaultErr::Integrity);
    }
    Ok(BoundRecordState {
        cap_org: cap.organization,
        aad_org: cap.organization,
        object: id.object,
        record: id.record,
        reference: id.reference,
        revision: id.revision,
    })
}

/// Mirror of `VerifiedTenantCap::begin` (`crates/tenant-vault/src/transaction.rs`).
pub fn begin_scoped_txn(
    cap: TenantCap,
    echoed_guc: Option<u128>,
) -> (res: Result<ScopedTxnState, VaultErr>)
    requires
        cap.wf(),
    ensures
        echoed_guc != Some(cap.organization) ==> (res is Err),
        match res {
            Ok(txn) => valid_scoped_txn(cap, echoed_guc, txn),
            Err(_) => echoed_guc != Some(cap.organization),
        },
{
    match echoed_guc {
        Some(installed) => {
            if installed == cap.organization {
                Ok(ScopedTxnState {
                    cap_org: cap.organization,
                    installed_guc: Some(installed),
                })
            } else {
                Err(VaultErr::Storage)
            }
        }
        None => Err(VaultErr::Storage),
    }
}

/// Mirror of `DekCache` lookup admission and invalidation epoch fencing (`crates/tenant-vault/src/cache.rs`).
pub fn dek_cache_admits(
    cache_owner: u128,
    current_epoch: u64,
    entry: &DekCacheEntry,
    req_org: u128,
    req_record: u128,
    req_provider_gen: u64,
    req_custody_gen: u64,
) -> (admitted: bool)
    ensures
        admitted == dek_cache_admit_spec(
            cache_owner,
            current_epoch,
            *entry,
            req_org,
            req_record,
            req_provider_gen,
            req_custody_gen,
        ),
{
    if cache_owner == 0u128 {
        return false;
    }
    if req_org != cache_owner || entry.owner != cache_owner {
        return false;
    }
    if entry.epoch != current_epoch {
        return false;
    }
    entry.record == req_record
        && entry.provider_generation == req_provider_gen
        && entry.custody_generation == req_custody_gen
}

/// Theorem 1 (Cryptographic & AAD Tenant Non-Interference):
/// For any two distinct organizations `org_a != org_b`, no valid capability for `org_a`
/// can bind a record owned by `org_b`, and any two valid `BoundRecordState` values for
/// `org_a` and `org_b` carry strictly disjoint AAD tenant commitments.
pub proof fn theorem_dek_and_aad_non_interference(
    cap_a: TenantCap,
    cap_b: TenantCap,
    id_a: RecordIdentity,
    id_b: RecordIdentity,
    bound_a: BoundRecordState,
    bound_b: BoundRecordState,
)
    requires
        cap_a.organization != cap_b.organization,
        valid_bound_record(cap_a, id_a, bound_a),
        valid_bound_record(cap_b, id_b, bound_b),
    ensures
        bound_a.aad_org != bound_b.aad_org,
        !valid_bound_record(cap_a, id_b, bound_a),
        !valid_bound_record(cap_b, id_a, bound_b),
{
    assert(bound_a.aad_org == cap_a.organization);
    assert(bound_b.aad_org == cap_b.organization);
    assert(bound_a.aad_org != bound_b.aad_org);
}

/// Theorem 2 (SQL Transaction Scope Completeness):
/// Every valid `ScopedTxnState` guarantees a non-zero tenant GUC strictly equal to
/// the capability's organization, and two distinct tenants never share a transaction scope.
pub proof fn theorem_scoped_txn_sets_tenant_config(
    cap_a: TenantCap,
    cap_b: TenantCap,
    guc_a: Option<u128>,
    guc_b: Option<u128>,
    txn_a: ScopedTxnState,
    txn_b: ScopedTxnState,
)
    requires
        cap_a.organization != cap_b.organization,
        valid_scoped_txn(cap_a, guc_a, txn_a),
        valid_scoped_txn(cap_b, guc_b, txn_b),
    ensures
        txn_a.installed_guc == Some(cap_a.organization),
        txn_b.installed_guc == Some(cap_b.organization),
        txn_a.installed_guc != txn_b.installed_guc,
        txn_a.installed_guc != Some(0u128),
{
    assert(txn_a.installed_guc == Some(cap_a.organization));
    assert(txn_b.installed_guc == Some(cap_b.organization));
}

/// Theorem 3 (DEK Cache Tenant Non-Interference & Epoch Fencing):
/// Directly over `dek_cache_admit_spec`: after invalidation advances the cache epoch,
/// or for any foreign tenant or nil cache owner, cache admission is strictly false.
pub proof fn theorem_dek_cache_non_interference_and_epoch_fencing(
    cache_owner: u128,
    old_epoch: u64,
    new_epoch: u64,
    entry: DekCacheEntry,
    req_org: u128,
    req_record: u128,
    req_provider_gen: u64,
    req_custody_gen: u64,
)
    requires
        entry.epoch == old_epoch,
        new_epoch != old_epoch || req_org != cache_owner || entry.owner != cache_owner || cache_owner == 0u128,
    ensures
        !dek_cache_admit_spec(
            cache_owner,
            new_epoch,
            entry,
            req_org,
            req_record,
            req_provider_gen,
            req_custody_gen,
        ),
{
}

/// Theorem 4 (Personal Principal Scope Non-Interference):
/// Directly over `valid_user_cap_result`: an authority for `user_a` can never mint an
/// `Ok(UserCap)` for any `claimed != user_a` or for nil `0`, and two distinct users
/// never produce colliding capabilities.
pub proof fn theorem_user_cap_non_interference(
    user_a: u128,
    claimed_b: u128,
    cap_a: UserCap,
    cap_b: UserCap,
)
    requires
        valid_user_cap_result(Some(user_a), user_a, Ok(cap_a)),
        claimed_b != user_a || claimed_b == 0u128,
    ensures
        cap_a.user != 0u128,
        !valid_user_cap_result(Some(user_a), claimed_b, Ok(cap_b)),
        !valid_user_cap_result(None, user_a, Ok(cap_b)),
{
}

} // verus!
