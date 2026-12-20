---
id: STORY-022.02
title: Qualify Argon2id and the three password-verifier protection profiles
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T10:11:03Z'
labels: []
dependencies:
  - STORY-022.01
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 39000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E2, E7, E8. Compare all six Argon2id memory profiles under the same synthetic load. Qualify STANDARD without a cloud or hardware dependency; evaluate HARDENED and MAX on compatible hardware.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Measure the full password matrix, backend throughput and latency, memory bandwidth, CPU, RSS, queueing, hostile-load behavior and cost; document attacker assumptions and compare offline resistance without invented probabilities.
- [ ] #2 Demonstrate isolated software HMAC-SHA-512 without a cloud or HSM for STANDARD, authenticated AES-256-GCM encryption with hardware-backed custody for HARDENED, and HSM-resident HMAC-SHA-512 with a non-exportable key for MAX. Record compatibility and assurance limits; mark unavailable hardware profiles unqualified.
- [ ] #3 Prove separate key custody, no persisted plaintext intermediate, progressive rehash and profile-specific key rotation/reset. Verify that outage, throttling or stale proofs cannot bypass writer or factor policy, and that no implicit profile fallback is possible.
- [x] #4 Produce a profile recommendation, operating capacity envelope or explicit no-qualification decision against the documented 60 logins/s and latency objectives.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for login, registration, recovery, renewal and provider failure. Native controls use RustCrypto Argon2id v19 and a dedicated software HMAC-SHA-512 authority. The selected memory is 524288 KiB. HSM and hardware-backed KMS profiles remain unqualified without separate hardware evidence.

The RFC 9106 section 5.3 control passed. The owner selected Argon2id v19 at 524288 KiB, t=3, p=4 with a separate software HMAC-SHA-512 authority. Explicit decision: the two-worker profile is unqualified for the throughput objective. The owner accepts this limitation for the current delivery. STORY-036 is deferred.
<!-- SECTION:NOTES:END -->
