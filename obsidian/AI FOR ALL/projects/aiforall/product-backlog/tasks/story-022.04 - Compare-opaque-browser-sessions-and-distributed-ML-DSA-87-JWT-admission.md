---
id: STORY-022.04
title: Compare opaque browser sessions and distributed ML-DSA-87 JWT admission
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T10:11:04Z'
labels: []
dependencies:
  - STORY-022.02
  - STORY-022.03
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 41000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E3, E4, E7, E8, E9. Compare the unsigned-authorization opaque baseline, per-use dual verification, bounded cached dual verification, and the distributed JWT candidate.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Define exact signed bytes, immutable browser/session/issuer/subject binding and cache validity/authority. Compare 256/512-bit credentials with HMAC-SHA-512 lookup and preserve required proof, factor, expiry and revocation semantics.
- [ ] #2 Demonstrate no usable partial session and correct rejection of identity/scope substitution, replay, stale/revoked state and stripped signatures; distinguish a stolen bearer token from possession-bound browser proof.
- [ ] #3 Measure requests and login end to end under the same load with cold, warm and failed caches. Check JWKS/header budgets, sustained availability, user impact and capacity against the qualification targets.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for any change to live browser admission or lookup. Compare the opaque and signed candidates in isolated fixtures first. ADR 0417 remains authoritative: the distributed JWT comparator cannot become a public user entry point.

The isolated conformance checks define the signed bytes, binding, current-state requirements and authenticated cache lifetime. A dedicated OpenBao role checks lookup consistency for both widths, rotation and retirement. RustCrypto and OpenSSL verified RFC 9964 Appendix A.1. Preserve the 32-byte browser reference. Candidate gateway integration and replay evidence remain open. Performance belongs to STORY-036.
<!-- SECTION:NOTES:END -->
