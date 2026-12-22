---
id: STORY-039.02
title: >-
  Propagate sub-100ms OpenFGA cache invalidations via Redis Pub/Sub across
  manual access removals
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-22T19:54:43Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0303-sentinel-sync-worker-fga.md
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/adr/0423-managed-directory-decisions.md
parent_task_id: STORY-039
priority: high
type: task
ordinal: 83000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Close the `15-60 s` permission revocation gap on manual `Hive` and `Manifesto` access-narrowing mutations (`remove_member`, role demotions, organization suspension/deletion, `ProjectSuspended`, project visibility downgrades) using **Redis Pub/Sub push invalidation** into `rustycog-permission` local caches with **`0 µs` steady-state read overhead**.

**Covers:** [STORY-039](story-039%20-%20Confirm-destructive-organization-and-account-actions-with-fresh-step-up-proof-and-instant-revocation.md), E3, E4 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 5a). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** S/M (`~1.0 week`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Complements: [STORY-031.01](story-031.01%20-%20Enforce-organization-deactivation-across-active-sessions.md) ([ADR 0423](../../../../../../docs/adr/0423-managed-directory-decisions.md))

## Critical Performance Pitfall & Architecture Advice

1. **Why push Pub/Sub beats synchronous Redis checks (`0 µs` vs `+0.5 ms`):**
   - Querying Redis synchronously on every `rustycog-permission` `check` would penalize every authenticated `GET` across `Hive` and `Manifesto` by `+0.4-0.8 ms`.
   - Instead, each service instance subscribes a lightweight background Tokio task (`ADR 0503` owned shutdown) to a dedicated Redis Pub/Sub channel (`authz:cache:invalidate`) while retaining a bounded short local cache TTL (e.g., `15 s`) and reconnect-flush fallback: if a pod loses its Redis Pub/Sub stream, it flushes its local permission cache immediately on disconnect/reconnect so it never serves stale cached `Allow` decisions!
2. **Coordinating with asynchronous `sentinel-sync` (`SQS` lag awareness):**
   - Merely evicting the local cache is insufficient if `OpenFGA` itself still holds the old tuple for `500 ms-3 s` while `SQS` -> `sentinel-sync` (`workers/sentinel-sync/src/reconcile.rs`) is in flight!
   - Solution: include a short-lived (`TTL = 30 s`) local **negative tombstone / generation floor** `(principal, object, min_epoch_or_deny_until)` in the Pub/Sub payload (or synchronous tuple delete / revision bump) so a re-query to `OpenFGA` during the `SQS` flight window cannot repopulate the revoked `Allow` before `sentinel-sync` deletes the tuple.
3. **Scope isolation:** Tombstones/evictions target the exact `(organization_id, principal)` or `(project_id)` scope so unrelated organizations and personal projects (`E4`) suffer zero cache churn.
4. **Verification:** Add multi-instance cache eviction + in-flight `SQS` delay integration tests (`rustycog-testing`) and `Backend k6 E2E: required` (`E3-E4` asserting `< 100 ms` denial after member removal and visibility downgrade).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Access-narrowing commits in Hive and Manifesto broadcast scoped Redis Pub/Sub invalidations with a short tombstone window covering SQS/sentinel-sync flight time, denying revoked permissions across all replicas in < 100 ms while adding 0 µs to steady-state cache hits.
- [x] #2 E2 - Redis Pub/Sub disconnect or lag flushes affected local cache entries fail-safe without evicting or denying permissions in unrelated organizations.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Durable writer-owned authorization journal crate (crates/authorization-journal), Hive/Manifesto migrations, and ordered sentinel-sync acknowledgment staged on Draft PR #172 (rebased onto c33b5e4f, Clippy 0/0, architecture-check PASS). E1/E2 remain open pending private Hive/Manifesto authorization writer HTTP routes, Redis wake wiring, and multi-replica < 100 ms deployed k6 verification.

PR #172 merged into origin/master at 64c89d8a8a537202074405c1dbf99933f3c9b3cb (RustyCog submodule e1fe9c024f750c642703d4c27d51b15db9d7743d). Delivered writer-owned durable authorization journal (crates/authorization-journal), Hive and Manifesto migrations and private mTLS authorization routes, ordered sentinel-sync OpenFGA projection acknowledgment, Redis TLS + per-service ACL Pub/Sub wake with LocalWake bounded drain barrier and EpochRetryChecker against concurrent Projected transition races, and bodyless RFC 9110 204 No Content responses in Manifesto. Verified full CI 51145208439 (58/58 PASS), SonarCloud OK (91.9% new coverage, 0 new issues, 0 security hotspots, 0.0% duplication), CodeQL Rust 51145208252 & automation 51145208518 PASS, and hosted 6-shard Kind /k6-e2e campaign 51149509317 PASS (6/6 shards, 22 cases, 724/724 checks, unified Allure 725/725, verify-current PASS, including auth-instant-revocation 15/15 checks with CACHE_TTL_SECONDS=15 active on Hive and Manifesto).
<!-- SECTION:NOTES:END -->
