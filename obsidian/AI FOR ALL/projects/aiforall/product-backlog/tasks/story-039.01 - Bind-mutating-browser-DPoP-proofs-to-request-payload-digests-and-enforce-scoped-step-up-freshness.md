---
id: STORY-039.01
title: >-
  Bind mutating browser DPoP proofs to request payload digests and enforce
  scoped step-up freshness
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-22T22:52:47Z'
labels:
  - security
  - technical
dependencies:
  - STORY-022.04
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/contracts/iam-browser-session.md
  - docs/adr/0510-web-e2e-coverage-and-contract-proof.md
parent_task_id: STORY-039
priority: high
type: task
ordinal: 82000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Extend [ADR 0415](../../../../../../docs/adr/0415-iam-browser-session-proof-binding.md)'s non-extractable WebCrypto ES256 DPoP browser-session profile with cryptographic HTTP body-digest binding (`sha256(body)`) on mutating requests and enforce fail-closed `< 300 s` Passkey/WebAuthn or TOTP step-up freshness on the six high-blast-radius administrative/account mutations.

**Covers:** [STORY-039](story-039%20-%20Confirm-destructive-organization-and-account-actions-with-fresh-step-up-proof-and-instant-revocation.md), E1, E2 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 2). **Delivery wave:** Wave 2 (Account & Tenant Bulkheads). **Relative effort:** L (`~3.0 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-022.04](story-022.04%20-%20Preserve-browser-session-binding-and-revocation.md)

## Performance & QoL Architecture Advice

1. **Keep `GET` read latency & Redis write amplification at zero (`~+0.45 ms` on mutations only):**
   - In `web/src/` (`browserClient.ts`) and `IAMRusty` `ext-authz` admission: compute base64url `sha256(body)` (`payload_hash` claim) via WebCrypto (`~0.2-0.3 ms`) and verify ECDSA P-256 via `aws-lc-rs` (`~80 µs`) on `POST`, `PUT`, `PATCH`, and `DELETE` requests.
   - Restrict atomic `jti` anti-replay ledger writes in Redis to mutating requests and session lifecycle endpoints; `GET`/`HEAD` requests continue using bounded server-nonce windows with **`0` Redis writes**.
   - Stream/cap request body buffering in Envoy before `ext-authz` using Pillar 6's `max_request_bytes` (`16 KiB` JSON default) so body hashing never buffers unbounded payloads.
2. **Strict anti-fatigue step-up catalog (`auth_time < 300 s`):**
   - Enforce fresh step-up (`step_up_verified_at` within `300 seconds` on the replicated IAM session record, satisfied by WebAuthn/Passkey user-verification assertion or local TOTP step consumption) **exclusively** on:
     1. Organization deletion or archival (`Hive`);
     2. Organization custody key rotation, mode change, or KMS withdrawal (`Hive`);
     3. Changing project visibility to `Public` (`Manifesto`);
     4. Creating, updating, or disabling enterprise SSO / directory connections (`Hive` / `IAMRusty`);
     5. Changing primary verified email or password (`IAMRusty`);
     6. Replacing or disabling MFA / recovery factors (`IAMRusty`).
   - **Never** attach step-up guards to routine login continuity, reads, comments, standard member role assignments, or private/internal project edits.
3. **Seamless Web step-up modal UX:**
   - When an endpoint returns `403` with `error_code: "step_up_required"`, `browserClient.ts` opens an inline step-up confirmation sheet (Passkey/TouchID primary, TOTP fallback), upgrades the active session's `step_up_verified_at` timestamp, and replays the exact user-initiated mutation once with a fresh DPoP proof so the user does not lose form state.
4. **Verification & UI Review:** Update `web/tooling/contract-twin/` ([ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)), obtain user visual approval on the step-up modal states, and qualify via `Backend k6 E2E: required` (`E1-E2`).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Mutating browser requests (POST/PUT/PATCH/DELETE) sign and verify a base64url sha256(body) claim in the ES256 DPoP proof with atomic jti replay rejection, rejecting tampered bodies or replayed proofs with 401/403 while keeping 0 Redis writes on GET requests.
- [x] #2 E2 - The six high-blast-radius endpoints reject sessions whose step_up_verified_at is missing or >= 300 seconds old with step_up_required, and succeed transparently via the Web inline Passkey/TOTP step-up modal without losing user form state.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #178 (56/56 CI + SonarCloud 95.7% + CodeQL PASS). Extended crates/browser-session-proof with mandatory canonical base64url sha256(body) payload_hash on mutations (0 replay ledger writes on GET/HEAD) and strict <300s step_up_verified_at across all 6 high-blast-radius endpoints (403 step_up_required). Delivered WebCrypto computePayloadHash, executeWithStepUpReplay, and inline Passkey/TOTP StepUpModal preserving form state (preview saved for user UI review).
<!-- SECTION:FINAL_SUMMARY:END -->
