---
id: STORY-039
title: >-
  Confirm destructive organization and account actions with fresh step-up proof
  and instant revocation
status: Done
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-22T22:52:50Z'
labels:
  - security
  - business
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/adr/0423-managed-directory-decisions.md
priority: high
ordinal: 78000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization owner, administrator, or security-conscious user, I want irreversible account and organization changes protected by a fresh confirmation factor and manual access removals enforced within 100 milliseconds, without interrupting my daily browsing or editing with repetitive prompts.

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Related: [STORY-004](story-004%20-%20Enable-two-factor-authentication-with-an-authenticator-app.md), [STORY-010](story-010%20-%20Stay-signed-in-while-using-oodhive.md), [STORY-022.04](story-022.04%20-%20Preserve-browser-session-binding-and-revocation.md), [STORY-031](story-031%20-%20Stop-a-departing-employees-access-to-my-organization.md)
- Technical work: [STORY-039.01](story-039.01%20-%20Bind-mutating-browser-DPoP-proofs-to-request-payload-digests-and-enforce-scoped-step-up-freshness.md), [STORY-039.02](story-039.02%20-%20Propagate-sub-100ms-OpenFGA-cache-invalidations-via-Redis-Pub-Sub-across-manual-access-removals.md)

References: [ADR 0511 — Fortress Hardening](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) · [ADR 0415 — IAM Browser Sessions](../../../../../../docs/adr/0415-iam-browser-session-proof-binding.md) · [ADR 0417 — Browser-Only Access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)

## Research, Security Rationale & Performance/QoL Guardrails

- **Security gap closed:** Non-extractable IndexedDB DPoP keys ([ADR 0415](../../../../../../docs/adr/0415-iam-browser-session-proof-binding.md)) block off-box cookie theft, but same-origin XSS or an unlocked workstation could still ride an active session to trigger irreversible actions, and manual `Hive`/`Manifesto` removals previously faced a `15-60 s` local `OpenFGA` cache + `SQS`/`sentinel-sync` propagation window.
- **QoL guardrail (zero MFA fatigue):** Step-up (`auth_time < 300 s` via WebAuthn/Passkey or TOTP) is strictly limited to six high-blast-radius destructive actions (organization deletion, custody key rotation/withdrawal, flipping a project to `Public`, enterprise SSO/directory changes, primary email/password change, MFA replacement) — **never** routine navigation, reads, or project edits — and replays the pending action automatically once confirmed.
- **Performance guardrail (`0 µs` AuthZ read overhead, `~+0.45 ms` mutation overhead):**
  - `sha256(body)` DPoP payload binding and Redis `jti` anti-replay writes execute on mutating methods only (`0` Redis writes on `GET`).
  - Manual revocations broadcast via **Redis Pub/Sub push invalidation** + short SQS-flight tombstones into `rustycog-permission` rather than polling Redis on every permission read.
- **Backend k6 E2E:** `required` (`E1-E4`). User review of the Web step-up confirmation modal is required before finalization.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Routine navigation, reads, comments, and ordinary project or member edits execute with zero step-up prompts while binding mutating browser requests cryptographically to their exact HTTP payload.
- [x] #2 E2 - Deleting an organization, rotating or withdrawing custody keys, flipping a project to Public, changing enterprise SSO/directory settings, or modifying primary email/MFA requires a fresh (< 5 minutes) Passkey/WebAuthn or TOTP step-up confirmation and fails closed without it.
- [x] #3 E3 - Removing a member, demoting their role, suspending a project, or downgrading project visibility from Public/Internal to Private denies previously cached organization and project permissions across active sessions within 100 milliseconds.
- [x] #4 E4 - Access to unrelated organizations and personal projects remains uninterrupted when a user's access is revoked in one organization.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Completed via STORY-039.01 (PR #178) and STORY-039.02.
<!-- SECTION:FINAL_SUMMARY:END -->
