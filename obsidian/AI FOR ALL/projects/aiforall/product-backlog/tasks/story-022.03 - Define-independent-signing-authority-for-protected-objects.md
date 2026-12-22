---
id: STORY-022.03
title: Define independent signing authority for protected objects
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-22T22:52:48Z'
labels: []
dependencies: []
documentation:
  - docs/adr/0304-jwt-acces-plateforme-rs256-jwks.md
  - docs/adr/0311-crypto-privee-deleguee-aux-providers.md
parent_task_id: STORY-022
type: spike
ordinal: 40000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E3, E6. Preserve key ownership, signer identity and purpose when a protected object requires independent signatures.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Where both signatures are required, use independent keys for ML-DSA-87 and category-5 SLH-DSA. Both must authenticate the same exact content and purpose.
- [x] #2 Reject missing, duplicate, mismatched, invalid or retired signatures. An object cannot select its own trusted issuers or key roles.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required if a deployed issuer or verifier changes. This delivery does not introduce a new application signature format or change the current platform token contract.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #178 (56/56 CI + SonarCloud PASS). Implemented DualSigningAuthority in crates/transit-transport/src/signing_authority.rs requiring independent ML-DSA-87 + Category-5 SLH-DSA signatures from operator-pinned keys.
<!-- SECTION:FINAL_SUMMARY:END -->
