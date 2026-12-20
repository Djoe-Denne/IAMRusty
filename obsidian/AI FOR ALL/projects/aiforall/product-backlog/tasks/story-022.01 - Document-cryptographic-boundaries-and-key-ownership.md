---
id: STORY-022.01
title: Document cryptographic boundaries and key ownership
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:54Z'
updated_date: '2026-12-20T14:31:57Z'
labels: []
dependencies: []
documentation:
  - docs/adr/0311-crypto-privee-deleguee-aux-providers.md
  - docs/contracts/password-verifier.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/organization-custody.md
parent_task_id: STORY-022
type: spike
ordinal: 38000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E1. Identify the service and operator responsible for each active key, credential, trust boundary and rotation decision.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Inventory first-party and deployment-controlled cryptographic call sites, trust boundaries, protocols, providers, key custody and exceptions against a pinned revision.
- [x] #2 Document authoritative contracts, standards maturity and unresolved compatibility or common-mode risks without marking proposals as implemented.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: no separate run for documentation. The service contracts cover the deployed boundaries. Service changes retain their own functional tests.
<!-- SECTION:NOTES:END -->
