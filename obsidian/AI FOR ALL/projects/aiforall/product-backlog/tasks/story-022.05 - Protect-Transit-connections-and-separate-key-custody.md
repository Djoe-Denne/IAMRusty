---
id: STORY-022.05
title: Protect Transit connections and separate key custody
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-22T22:52:49Z'
labels: []
dependencies: []
documentation:
  - docs/contracts/password-verifier.md
  - docs/contracts/organization-custody.md
  - docs/adr/0311-crypto-privee-deleguee-aux-providers.md
parent_task_id: STORY-022
type: spike
ordinal: 42000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E1, E5, E7. Keep provider connections private and encryption keys separate from signing and password authority.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 IAM and Hive require TLS 1.3, X25519MLKEM768, TLS_AES_256_GCM_SHA384 and the configured private roots on Transit connections. Reject weaker settings and incompatible endpoints.
- [x] #2 Keep password HMAC, organization wrapping and signing keys separate. Preserve fresh AES-256-GCM nonces, versioned rotation and restoration checks.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required on deployed provider paths. The IAM and Hive adapters have independent identities. The MAX transport and hardware-backed profiles remain disabled.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Verified X25519MLKEM768 + TLS13_AES_256_GCM_SHA384 transit policy in crates/transit-transport and tenant custody DEK separation in crates/tenant-vault (PR #178).
<!-- SECTION:FINAL_SUMMARY:END -->
