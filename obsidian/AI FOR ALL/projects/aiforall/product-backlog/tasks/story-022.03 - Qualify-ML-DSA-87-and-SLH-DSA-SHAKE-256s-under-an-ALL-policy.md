---
id: STORY-022.03
title: Qualify ML-DSA-87 and SLH-DSA-SHAKE-256s under an ALL policy
status: Accepted intent
assignee: []
created_date: '2026-12-08T17:48:55Z'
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
E3, E6, E8. Evaluate artifact, document, trust manifest, privileged and session signatures through standardized envelopes and independent keys.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Compare standards-compatible encodings and libraries/providers with independent vectors, raw signing input, key isolation, reproducible cross-provider verification and size limits; do not treat compact JWS or a JOSE draft as the qualified pair.
- [ ] #2 Verify binding to the same content and rejection when either signature is invalid, missing, mismatched, retired or twice attributed to one provider; document surviving guarantees under an isolated family failure.
- [ ] #3 Measure both algorithms separately for key generation, signing, verification, signer quota, CPU/RSS and durable size; identify qualified alternatives or report an unavailable signing boundary.
<!-- AC:END -->
