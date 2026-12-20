---
id: STORY-022.03
title: Qualify ML-DSA-87 and category-5 SLH-DSA variants under an ALL policy
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T10:11:04Z'
labels: []
dependencies:
  - STORY-022.01
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 40000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E3, E6, E8. Evaluate artifact, document, trust manifest, privileged and session signatures through standardized envelopes and independent keys. Compare SHAKE-256s, SHAKE-256f, SHA2-256s and SHA2-256f with ML-DSA-87 fixed, before hardware sizing.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Compare standards-compatible encodings and libraries/providers with independent vectors, raw signing input, key isolation, reproducible cross-provider verification and size limits; do not treat compact JWS or a JOSE draft as the qualified pair.
- [x] #2 Verify binding to the same content and rejection when either signature is invalid, missing, mismatched, retired or twice attributed to one provider; document surviving guarantees under an isolated family failure.
- [ ] #3 On equivalent software and hardware, measure key generation, signing and verification separately for ML-DSA-87 and all four SLH-DSA candidates. Report signer quota, latency, throughput, CPU/RSS and durable size with exact versions and reproducible fixture parameters.
- [ ] #4 Compare 34,419 and 54,483 raw bytes per pair and the measured availability trade-off at the 60 logins/s target; assess shared hash dependencies. Recommend a qualified variant per use or report that none qualifies, without treating external rates or ideal core counts as end-to-end results.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: no separate run for the isolated signature and interoperability experiments. Application issuance cannot be enabled from component results. Check both independent verifiers, exact binding, raw sizes and the four SLH variants.

RustCrypto and OpenSSL 3.5.4 cross-verified all five individual algorithms and four CMS pairs. The published NIST sample set matched all 71 expected outcomes. Keep independent keys and the ALL policy. No variant is approved for deployment. Criteria 3 and 4 remain open for the separate performance investigation.
<!-- SECTION:NOTES:END -->
