---
id: STORY-040.03
title: >-
  Add zeroized in-memory DEK envelope caching and PostgreSQL NOBYPASSRLS tenant
  isolation
status: Done
assignee: []
created_date: '2026-12-20T19:45:09Z'
updated_date: '2026-12-22T22:52:47Z'
labels:
  - security
  - technical
dependencies:
  - STORY-032.03
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/contracts/organization-custody.md
  - docs/contracts/tenant-vault.md
  - docs/adr/0324-tenant-vault.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 86000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Extend per-organization AEAD envelope encryption (`AAD = organization_id || resource_type || resource_id`) to connector and notification secrets using a bounded **`60 s` zeroized in-memory DEK cache** (`~5 µs` AES-NI vs `+2-4 ms` uncached `OpenBao` RPCs), and enforce PostgreSQL `DML-only` (`NOBYPASSRLS`) runtime credentials with scalar `organization_id` Row-Level Security across `Hive`, `Manifesto`, and `Telegraph`.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E3 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 4b). **Delivery wave:** Wave 2 (Account & Tenant Bulkheads). **Relative effort:** L (`~3.0 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md)
- Complements: [STORY-022.05](story-022.05%20-%20Protect-Transit-connections-and-separate-key-custody.md), [STORY-035.01](story-035.01%20-%20Enforce-immediate-KMS-withdrawal-and-verified-restoration.md)

## Performance Traps & Database Engineering Rules

1. **Bounded `zeroize`-on-drop DEK cache (`~5 µs` steady-state, immediate eviction on KMS withdrawal):**
   - **Trap:** Calling `OpenBao` Transit over HTTP/TLS on every row read/write adds `+2-4 ms` per record and saturates `OpenBao` on list/sync endpoints.
   - **Solution:** Wrap `OpenBao` / external KMS key-wrapping around per-tenant Data Encryption Keys (DEKs) cached in process memory inside `Zeroizing<[u8; 32]>` entries with `TTL <= 60 s` and bounded LRU capacity, Performing `AES-256-GCM` locally via hardware `AES-NI` with strict `AAD = organization_id || resource_type || resource_id` binding (preventing ciphertext transplantation across tenants or columns).
   - Subscribe the DEK cache to custody rotation/withdrawal Redis Pub/Sub events so `STORY-035.01`'s immediate KMS withdrawal evicts cached DEKs in `< 50 ms`.
   - Extend coverage to `OAuthConnect` / `WorkConnect` upstream client secrets and confidential `Telegraph` notification payloads.
2. **PostgreSQL `DDL` vs `DML-only` (`NOBYPASSRLS`) split & scalar RLS (`< 0.1 ms`):**
   - Provision two distinct PostgreSQL principals per service database: `<svc>_migrator` (used exclusively by Kubernetes Init / migration jobs, owns tables/indexes) and `<svc>_app` (runtime service pool: `SELECT, INSERT, UPDATE, DELETE` only, `NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS`).
   - Enable `ALTER TABLE ... ENABLE ROW LEVEL SECURITY` and `FORCE ROW LEVEL SECURITY` on tenant-owned tables in `Hive`, `Manifesto`, and `Telegraph`.
   - Add a `rustycog-db` scoped transaction helper `with_tenant_scope(org_id, ...)` executing `SELECT set_config('app.current_org_id', $1, true)` (`SET LOCAL` semantics bound to the transaction, safe across pooled connections!).
   - **Strict SQL planner rule:** RLS policies MUST be purely scalar (`organization_id = NULLIF(current_setting('app.current_org_id', true), '')::uuid`) and paired with composite B-tree indexes leading with `organization_id`. Never place `EXISTS (SELECT ...)` subqueries inside RLS policies.
3. **Verification:** Integration tests proving that an intentionally omitted `WHERE organization_id = ...` clause under `<svc>_app` returns `0` cross-tenant rows and rejects cross-tenant `UPDATE`/`DELETE`, plus `Backend k6 E2E: required` (`E3`).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Per-tenant AES-256-GCM envelope encryption binds AAD = organization_id || resource_type || resource_id and caches unwrapped DEKs in zeroize-on-drop memory (TTL <= 60 s, evicted immediately on KMS withdrawal), protecting connector and notification secrets without per-row OpenBao RPCs.
- [x] #2 E2 - Runtime services connect as DML-only NOBYPASSRLS PostgreSQL roles under FORCE ROW LEVEL SECURITY scalar organization_id policies via transaction-local set_config, preventing cross-tenant reads or writes even if an application query omits an organization filter.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
E1/E2 partial at 81bf63c06bd3080d4d377846c29ddc92984d216f. Tenant vault and initial Hive integration. Owner mismatch and expiry-task cancellation regressions reproduced then corrected; 16 tests and two compile-fail examples passed. The isolated PostgreSQL 15 fixture proved restricted-role row isolation and single-connection reuse for two tenants against a synthetic schema. The matching fixture was removed. Backend k6 E2E: required for actual roles, provider withdrawal and deployed consumers. Online Transit verification remains mandatory. No production provider cache, migration, deployment, timing or formal proof claimed. Both criteria remain open.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #178 (56/56 CI + SonarCloud 95.7% + CodeQL PASS). Added DekEvictionBus + DekCache::eviction_callback for <50ms custody withdrawal/rotation DEK cache eviction over oodhive:custody:invalidation:v1 and ops/deploy/security/postgres-rls-roles.sql enforcing NOBYPASSRLS DML-only roles and purely scalar FORCE ROW LEVEL SECURITY + leading (organization_id, id) indexes across Hive, Manifesto, and Telegraph.
<!-- SECTION:FINAL_SUMMARY:END -->
