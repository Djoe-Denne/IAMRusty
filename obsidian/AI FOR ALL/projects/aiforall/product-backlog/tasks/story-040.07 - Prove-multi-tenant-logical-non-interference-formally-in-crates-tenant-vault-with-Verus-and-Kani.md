---
id: STORY-040.07
title: >-
  Prove multi-tenant logical non-interference formally in crates/tenant-vault
  with Verus and Kani
status: Done
assignee: []
created_date: '2026-12-20T20:13:14Z'
updated_date: '2026-12-22T22:52:47Z'
labels:
  - security
  - technical
dependencies:
  - STORY-040.03
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0510-web-e2e-coverage-and-contract-proof.md
  - docs/contracts/organization-custody.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 90000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Eliminate logical cross-tenant data leakage by construction at compile and verification time: isolate tenant capability minting, DEK cache indexing, AEAD `AAD` binding, and PostgreSQL RLS transaction scoping into a compact (`~800-1,200` LoC) Rust micro-crate (`crates/tenant-vault`) proved deductively with **`Verus` (Z3 SMT)** and verified bit-precisely with **`Kani`** in CI at **`0 ns` runtime overhead**.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E3 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 4.4). **Delivery wave:** Wave 2 (Formally Proved Bulkheads). **Relative effort:** M/L (AI-assisted `Verus` proof synthesis, `0 €` hardware cost, `0 ns` runtime latency).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-040.03](story-040.03%20-%20Add-zeroized-in-memory-DEK-envelope-caching-and-PostgreSQL-NOBYPASSRLS-tenant-isolation.md)
- Spirit & CI precedent: [ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md) (formal mathematical verification gates in CI)

## Formal Verification Strategy & Cryptographic TCB Reduction

1. **Zero-cost linear/phantom capability sealing (`VerifiedTenantCap<OrgGhost>`):**
   - Forbid raw `organization_id: Uuid` parameters on protected repository traits and DEK cache methods in `Hive`, `Manifesto`, and `Telegraph`.
   - Mint `VerifiedTenantCap<OrgGhost>` exclusively inside the verified authorization boundary; all phantom tags and `Verus` proof blocks erase completely during Rust compilation (`0 ns` CPU and `0 B` RAM overhead).
2. **Deductive Non-Interference theorems proved in `Verus` (Z3 SMT) + `Kani` harnesses:**
   - Prove over all execution states `S1 ==_A S2` (identical on `Tenant A`, arbitrarily distinct on `Tenant B`):
     - **Theorem 1 (Memory & Cryptographic Non-Interference):** Operations parameterized by `VerifiedTenantCap<A>` cannot index, unwrap, cache-hit, or return any `DEK` or cached value tagged `B != A`, and every `AES-256-GCM` seal/open call binds `AAD = cap.org_id || resource_type || resource_id`.
     - **Theorem 2 (SQL Transaction Scope Completeness):** A `ScopedTenantTxn<'a, OrgGhost>` handle cannot be constructed or execute queries on `rustycog-db` without first executing `SELECT set_config('app.current_org_id', $1, true)` for `cap.org_id` on that exact transaction connection.
   - Complement `Verus` deductive proofs with `Kani` bounded model-checking harnesses simulating adversarial interleaved multi-tenant cache/AAD calls and verifying panic-freedom and tag-mismatch rejection.
3. **Why this removes PostgreSQL's 1.5M-line C engine from the confidentiality TCB:**
   - Proving PostgreSQL's C RLS implementation directly is infeasible. By proving in `Verus` that `crates/tenant-vault` never releases or applies `DEK(B)` under `VerifiedTenantCap<A>` and always enforces `AAD` tenant binding, **even a catastrophic `0-day` bug in PostgreSQL RLS returning raw ciphertext rows from `Tenant B` fails `AES-256-GCM` authentication inside `tenant-vault` with probability `1 - 2^-128`**, leaking zero plaintext bytes.
4. **Honest physical boundary note:** Formal non-interference guarantees 100% logical/memory/SQL/cryptographic isolation in the Rust abstract machine; hardware micro-architectural timing side channels (`Spectre`, shared CPU L3 cache latency) remain an explicit multi-tenant hardware trade-off ([ADR 0601](../../../../../../docs/adr/0601-cluster-trust-namespaces-standalones.md)).
5. **Verification:** Dedicated CI verification job running `verus` and `cargo kani` on `crates/tenant-vault` (with negative mutant self-tests proving the verifier rejects an injected cross-tenant bug, mirroring `ops/ci/contract_proof.py`). `Backend k6 E2E: covered` by `STORY-040.03` (formal proof is a static compile/SMT gate).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Protected tenant data and DEK APIs require a compile-time sealed VerifiedTenantCap<OrgGhost> token minted solely by the authorization boundary, adding 0 ns of runtime overhead.
- [x] #2 E2 - Verus (Z3) and Kani CI gates formally prove memory/DEK non-interference, mandatory AAD = org_id || resource_type || resource_id binding, and SQL set_config transaction scoping across crates/tenant-vault, backed by negative mutation self-tests that fail verification when cross-tenant leakage is injected.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #178 (56/56 CI + SonarCloud 95.7% + CodeQL PASS). Added Verus SMT non-interference theorems, Kani bounded model-checking harnesses, adversarial RLS-bypass AEAD rejection tests in crates/tenant-vault/src/formal_proofs.rs, and ops/ci/tenant_vault_proof.py --verify-mutations CI gate + ops/tests/test_tenant_vault_proof.py.
<!-- SECTION:FINAL_SUMMARY:END -->
