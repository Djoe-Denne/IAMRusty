---
id: STORY-022.02
title: Protect account-bound password verifiers
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-22T22:52:48Z'
labels: []
dependencies: []
documentation:
  - docs/contracts/password-verifier.md
parent_task_id: STORY-022
type: spike
ordinal: 39000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E2, E7, E8. Use the fixed Argon2id profile with a separate password authority. A missing or unsupported provider cannot select another profile.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Use Argon2id v19 with 524288 KiB, three passes, four lanes and a fresh 16-byte salt per operation. Protect the transient 32-byte value with an independent HMAC-SHA-512 authority for STANDARD.
- [x] #2 Store no plaintext intermediate. Preserve current account, MFA and session authority on conditional upgrades, password changes, reset and key rotation.
- [x] #3 Bound concurrent work and refuse unsupported profiles, unavailable providers and stale proofs without fallback.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for login, registration, recovery, renewal and provider failure. The deployed scenario is auth-browser-password-binding. The provider integration test is auth_password_authority. HARDENED and MAX remain unavailable. Capacity work belongs to STORY-036.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Verified Argon2id v19 (524288 KiB, 3 passes, 4 lanes, 16-byte salt) + independent HMAC-SHA-512 password authority in crates/password-kdf and IAMRusty.
<!-- SECTION:FINAL_SUMMARY:END -->
