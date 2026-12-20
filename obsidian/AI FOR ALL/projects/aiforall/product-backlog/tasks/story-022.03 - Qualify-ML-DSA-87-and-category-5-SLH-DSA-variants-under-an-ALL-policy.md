---
id: STORY-022.03
title: Qualify ML-DSA-87 and category-5 SLH-DSA variants under an ALL policy
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T09:10:47Z'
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
- [x] #3 On equivalent software and hardware, measure key generation, signing and verification separately for ML-DSA-87 and all four SLH-DSA candidates. Report signer quota, latency, throughput, CPU/RSS and durable size with exact versions and reproducible fixture parameters.
- [x] #4 Compare 34,419 and 54,483 raw bytes per pair and the measured availability trade-off at the 60 logins/s target; assess shared hash dependencies. Recommend a qualified variant per use or report that none qualifies, without treating external rates or ideal core counts as end-to-end results.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: no separate run for the isolated signature and interoperability experiments. Application issuance cannot be enabled from component results. Check both independent verifiers, exact binding, raw sizes and the four SLH variants.

At ba6acd61, isolated RustCrypto and OpenSSL 3.5.4 cross-verified all five individual signatures and four detached CMS pairs in both directions. The hash-pinned NIST ACVP samples matched all 71 external pure-mode verification results. Closed key assignments and exact expected content are required for both signers; positive evidence from only one family cannot complete admission. The 1 KiB release grid measured key generation, signing and verification, CPU, peak RSS and sizes. The fastest measured individual SLH signer averaged 56.25 operations/s before any other login work. Shared software custody, shared CMS digest, operational independence and missing sustained capacity preclude selecting a production pair. Reject a rollout for all five uses. See docs/contracts/cryptography-results.md for raw versus DER sizes, controls, review limits and reproduction.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Completed the comparative software qualification with an explicit no-qualification decision for every deployment use. Kept the standard CMS candidate outside application dependencies. This decision does not certify the primitive implementations, operating environment, hardware, or production performance.
<!-- SECTION:FINAL_SUMMARY:END -->
