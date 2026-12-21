# Tenant vault: organization isolation contract

**Status:** proposed integration contract for STORY-040 E3 and STORY-040.03
E1/E2. See [ADR 0324](../adr/0324-tenant-vault.md) and the existing
[organization custody contract](organization-custody.md).

## Ownership and admission

The resource owner resolves the organization from its own authoritative
mapping. Check the authenticated peer, exact issuer and subject, current
permissions and requested operation. Repeat that work on queue execution.
Only references may cross a queue boundary. A browser session, path UUID,
record row, provider reference or previous successful read is insufficient.

`TenantAuthority` is a trusted service adapter. Implement it on a private
type representing the admitted operation or authoritative lookup.
`VerifiedTenantCap::verify` requires the non-nil resolved owner to match the
claim. Its result has private fields, carries the issuing type, and is
consumed by `bind` or `begin`. It conveys a scope; the service still checks
current authorization. Do not retain it in a session, job or cache.

Hive consumes the kernel inside `services/Hive/infra/src/custody/`:

- The initial lookup checks the registered `organizations.id`. This catalogue
  is the unscoped bootstrap source. It establishes that the organization
  exists. Project access comes from the admitted service operation. The
  custody row must match that organization, its creation choice and a positive
  generation. The scoped transaction supplies the in-memory registered owner
  independently of the policy JSON and record columns. Shared wrapping keys
  still require this owner. Administrative operations retain their separate
  grant locks.
- `ProtectedStore::recover` loads a ready policy and finds the confirmed
  record. `find` checks the returned organization, object, record, revision
  and purpose against the request. Snapshot and rotation batches check every
  owner and, where applicable, the requested snapshot before provider work.
  The active reference, provider fingerprint, usable version and online
  unwrap remain mandatory. A failed final generation fence discards the
  zeroizing result.
- Sealing finishes before the writer lock. Capacity, the parent revision,
  audit and publication checks still run inside their existing commit
  boundaries. Only the authenticated project writer can settle a matching
  issuer-qualified receipt. Early cancellation can precede preparation;
  settlement cannot unwrap data or restore access.

Eligibility is limited to real organization resources. Personal projects,
account inboxes, recovery paths and global records have no synthetic tenant.
Connector adoption needs an independent organization mapping and current
authorization. This change adds no connector storage or confidential
notification payload.

## E1 — immutable records and DEK use

`RecordId` requires non-nil organization, object, record and key-reference
UUIDs, a nonnegative `i64` revision and a canonical service purpose. Hive
uses the `snake_case` spelling of its existing `Purpose` enum. Preserve the
following v1 input, in order, for SHA-256:

1. ASCII `oodhive/custody/aes256gcm/v1`.
2. Organization, object, immutable record and registered key reference,
   each in its 16-byte UUID representation.
3. Eight-byte big-endian revision.
4. The JSON string encoding of the purpose, including both quotes.

The digest is both the AES-256-GCM associated data and the bytes encoded
with standard Base64 for the Transit context. A wrapping version change
preserves these bytes. `BoundRecord` supplies this context to AWS-LC through
`aws-lc-rs`; callers cannot supply arbitrary AAD. Keep the 1–65,536 byte
payload bound, 12-byte library nonce and 16-byte authentication tag. Hive
generates a fresh 32-byte key for each record, checks the wrap/unwrap round
trip and keeps its continuity probe and rewrap verification.

### Opt-in cache

`DekCache<A>` requires an explicit `CacheAuthority`. Hive Transit, including
shared, dedicated and enterprise modes, has no such implementation. All
current Hive reads still use online provider authorization and unwrap.

- A cache has one immutable service-resolved organization, 1–256 LRU entries
  and a positive TTL up to 60 seconds. A service adopting it must also bound
  the number of active caches and concurrent loads. No global tenant registry
  is created by the kernel.
- `with_current` must resolve the caller and the exact operation independently
  and hold the authority's read fence through the callback. Compare all
  `KeyIdentity` fields, including record identity, provider fingerprint,
  positive provider and custody generations, exact key version and wrapped
  key bytes. Generation numbers must never be reused after withdrawal,
  restoration or provider replacement. The source must reject unavailable
  authority, stale observations and unusable versions.
- The cache indexes the owner, record ID, v1 context, provider fingerprint,
  both generations, version and digest of the exact wrapped key. A miss
  loads an authorized key outside the cache lock. The vault repeats the
  live check before use. Hits still authenticate the entire payload. No
  caller receives a cached key or an authorization decision.
- Invalidation clears the owner's entries and replaces a local epoch.
  In-flight operations check the epoch before use and release. Authority
  errors and failed authentication discard cached material. Wire withdrawal,
  rotation and loss of freshness to `invalidate` before enabling a provider.
  Notifications can accelerate eviction; they cannot authorize a read.
- Keys are boxed `Zeroizing<[u8; 32]>` values. Removing an entry or dropping
  the cache drops its wrapper. Hits do not move the expiration deadline.
  Check expiry synchronously, including at the boundary. A single Tokio
  timer task per cache retires idle entries. Cancelling it clears all keys
  and permanently closes admission under the same lock, before task
  completion becomes observable. Invalidation cannot reopen a retired cache.
  Supply a time-enabled runtime for the lifetime of the
  cache. Task scheduling can delay physical cleanup;
  it does not extend eligibility. No physical memory erasure, timing or
  provider latency guarantee follows from these checks.

## E2 — transaction initialization and deployment

`VerifiedTenantCap::begin` starts a fresh `READ COMMITTED` transaction on
the writer. Its first application statement binds the canonical UUID text
as `$1` in `SELECT set_config('app.current_org_id', $1, true) AS tenant_scope`.
Only the exact returned value allows construction of `ScopedTenantTxn<A>`.
All scoped operations borrow that transaction. Commit and rollback consume
the handle; errors and cancellation drop the transaction. Preserve explicit
organization predicates. Never set the tenant on a session, switch tenant
inside a transaction, or run the protected query on the pool.

Deployment prerequisites, separate from the kernel:

1. Keep schema ownership and migration execution separate from the runtime.
   The application role is a non-owner with only required DML privileges,
   `NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS` and no membership that
   confers elevated authority. Start pools with no tenant setting.
2. Enable and force RLS on mapped organization tables. Use the same scalar
   predicate for visibility and writes:
   `organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid`.
   Lead the relevant B-tree indexes with `organization_id`. Keep ownership
   joins and permission checks outside the policy.
3. Inventory all access paths before activation. In Hive this includes
   creation intents, custody, audit, project publications and preparations,
   protected records, snapshots and copies. Organization creation and replay
   in `infra/src/transaction/creation.rs` need separate integration. Preserve
   catalogue bootstrap and the independent recovery path. Review Manifesto,
   Telegraph and tenant-owned connector data against their own mappings.

No migration, runtime role change or policy deployment is included here.
The kernel trusts service SQL, the database and its transaction semantics.
Borrowing a `DatabaseTransaction` permits arbitrary trusted repository SQL;
the type alone cannot police that SQL or other database handles.

## Verification gates

- `crates/tenant-vault/tests/records.rs` fixes the v1 context vector and
  checks owner and record mismatch, payload bounds and authentication.
  `tests/cache.rs` drives the public cache with synthetic current authority,
  real AEAD, changed grants, load and release races, expiry and eviction.
- Hive custody tests cover provider-owner refusal and record identity. The
  opt-in `scoped_writer_reuses_one_connection_without_carrying_a_tenant`
  fixture exercises a disposable PostgreSQL 15 database, a restricted role,
  two owners with shared object and record IDs, unfiltered SQL, rollback,
  drop, generation conflict and failed initialization. Its role and schema
  are synthetic. Run `./ops/tests/it-native.ps1 -Suite hive -TestBinary hive_custody_scope`
  under the native fixture lease. This selects exactly the ignored library
  test and requires one passing result. Requalify `organization_custody` with
  its real provider fixture for online withdrawal, publication and recovery.
- **Backend k6 E2E: required** for STORY-040 E3 / STORY-040.03 E1 and E2.
  Verify cross-organization denial, authorized recovery, warm and queued
  refusal immediately after withdrawal, and restoration under the deployed
  role and policy configuration. Evidence is pending.

### Isolated evidence, 2026-12-21

The existing Hive adapter at `81bf63c0` returned the provider error for a
record whose organization had changed. The new check rejects the same row
before provider access; the matching control still reaches the provider.
The Windows fixture `it-8e998321c9044087ad4391cd6b9aa56a` ran the selected
PostgreSQL test once. The single owned container was removed. The test
used a synthetic role and schema, not a migrated deployment.

An independent review identified an interval between expiry cleanup and
the runtime reporting task completion. A deterministic test held that
interval open and reproduced readmission. The corrected cache refused
the operation without a second unwrap, including after explicit
invalidation. The `tenant-vault` suite passed 16 tests and two compile-fail
examples. These results establish neither a deployed withdrawal deadline
nor formal verification.

### STORY-040.07 proof plan

- **E1:** model the issuer boundary, private capability construction and
  consumption. `A` currently brands the service authority type. A future
  per-organization brand must distinguish two organizations issued by the
  same service, prevent escape and cover every protected repository entry.
- **E2:** relate actual `bind`, key comparison, expiry, invalidation, load,
  release and transaction initialization to a small state model. Establish
  that an operation for one owner cannot use another owner's entry or
  release its plaintext, and that each scoped handle follows successful
  initialization on the same connection. Model failed and interleaved
  transitions. Specify the trusted service mapping, live authority guard,
  AEAD library, clock, executor and database assumptions explicitly.
- Plan Verus obligations, bounded Kani harnesses and negative controls for
  omitted owner, context, epoch and initialization checks. Require independent
  review of model-to-code correspondence and the eventual CI gate. No formal
  proof, whole-system isolation or zero-overhead claim is made here.
