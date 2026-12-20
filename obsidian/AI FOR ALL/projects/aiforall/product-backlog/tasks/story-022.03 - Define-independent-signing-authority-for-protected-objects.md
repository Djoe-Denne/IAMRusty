---
id: STORY-022.03
title: Define independent signing authority for protected objects
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T14:31:58Z'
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
- [ ] #1 Where both signatures are required, use independent keys for ML-DSA-87 and category-5 SLH-DSA. Both must authenticate the same exact content and purpose.
- [ ] #2 Reject missing, duplicate, mismatched, invalid or retired signatures. An object cannot select its own trusted issuers or key roles.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required if a deployed issuer or verifier changes. This delivery does not introduce a new application signature format or change the current platform token contract.
<!-- SECTION:NOTES:END -->
