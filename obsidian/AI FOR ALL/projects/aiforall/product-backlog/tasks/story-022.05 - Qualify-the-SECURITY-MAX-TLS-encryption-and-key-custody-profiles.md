---
id: STORY-022.05
title: Qualify the SECURITY MAX TLS, encryption and key-custody profiles
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T07:01:30Z'
labels: []
dependencies:
  - STORY-022.01
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 42000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E1, E5, E7, E8. Prove the exact negotiated group on each controlled leg and document data-at-rest and key-custody boundaries.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Qualify SecP384r1MLKEM1024 on sensitive controlled hops, preserve the non-MAX baseline, refuse unauthorized downgrades and record exact peer versions, compatibility and CPU/network costs.
- [ ] #2 Exercise AES-256-GCM nonce uniqueness and key rotation across writers and restores, purpose-separated HMAC/encryption/signing keys, and provider custody; record HQC maturity without adopting it.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for deployed controlled hops and restored custody. An isolated TLS negotiation is evidence only for those named endpoints. No external hardware provider is available for qualification.
<!-- SECTION:NOTES:END -->
