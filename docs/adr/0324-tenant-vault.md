# ADR 0324 — Bind organization records and transactions to service-proven ownership

- Status: **Proposed**
- Date: 2026-12-21
- Scope: STORY-040 E3, STORY-040.03 E1/E2; proof planning for STORY-040.07 E1/E2
- Related: [principal authority](0314-principal-authority-through-openfga.md),
  [Hive ownership](0402-hive-organisations.md),
  [organization custody](../contracts/organization-custody.md),
  [tenant vault contract](../contracts/tenant-vault.md),
  [proposed hardening program](0511-production-fortress-defense-in-depth-hardening.md).

## Context

Manifesto resolves a private project's organization and checks the caller.
Hive checks current project permissions and organization policy, manages
key assignments and authenticates immutable records. Several organizations
can share a wrapping provider. Selecting that provider alone cannot identify
the owner of a returned row. A pooled database connection can also serve
different organizations in consecutive transactions.

The existing custody contract requires a fresh data key per immutable write,
online provider authorization, and a final writer fence. None of the current
Transit profiles supplies a separate live authorization guarantee equivalent
to its online unwrap. Reusing the last successful decision for a time window
would extend access after withdrawal.

## Proposal

1. Put the common checks in `crates/tenant-vault`. A private service authority
   supplies the resolved owner. `VerifiedTenantCap<A>` compares it with the
   expected organization and is consumed by one record binding or transaction
   initialization. The service remains accountable for authenticating its peer,
   resolving the resource and checking the issuer-qualified principal on each
   operation. A worker repeats those checks when it starts queued work.
2. Keep Hive's exact v1 wrapping context and AES-256-GCM record format.
   Include the organization, object, record, key reference, revision and
   purpose. Keep the wrapping version independently replaceable. Validate the
   row against the admitted resource before contacting the provider. Keep
   provider calls outside database transactions, and retain the writer
   generation check before release or publication.
3. Offer a bounded, single-organization DEK cache only to providers that
   implement the live authority contract. Recheck after a load, fence pending
   loads on invalidation and authenticate every payload. Retain zeroizing
   entries for at most 60 seconds of eligibility. Existing Hive providers
   continue to unwrap online for each read. A future adapter must demonstrate
   equivalent freshness and event handling before enabling reuse.
4. Initialize `app.current_org_id` with parameterized transaction-local
   `set_config` and confirm its result on the exact transaction exposed to
   repository code. Keep explicit predicates and compare returned owners.
   Deployment requires a separate schema owner and a DML-only `NOBYPASSRLS`
   application role, forced scalar RLS and organization-leading indexes.
   Enable policies only after all writers, including creation and replay, can
   establish the correct scope.

## Alternatives and consequences

- A tenant-wide payload key would couple independent immutable records and
  change backup and rotation semantics. The cache indexes one wrapped record
  and its exact versions at a time.
- A session setting would couple scope to pool reuse. Transaction-local scope
  adds database operations, including a catalogue lookup for Hive bootstrap.
  The application must keep its trusted SQL within the initialized transaction.
- A notification alone can be delayed or lost. The authoritative decision
  gates every use, even when a local entry is warm. Existing Transit latency
  and availability remain part of the service contract.
- Personal projects, account inboxes, recovery and global resources retain
  their own ownership models. Only connector data with a proven organization
  owner is eligible for later integration. Telegraph continues to receive
  approved notices and references without confidential project content.

## Qualification

The [contract](../contracts/tenant-vault.md) separates the implemented
interfaces from migration, deployment, provider and verification gates. The
Rust type parameter identifies the issuing authority type. Per-organization
branding and non-interference proofs remain future work under STORY-040.07.
This proposal changes no existing ADR status.
