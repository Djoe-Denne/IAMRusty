---
id: STORY-029.01
title: Define the source of truth for enterprise identities and memberships
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:52Z'
labels:
  - enterprise
  - technical
dependencies: []
documentation:
  - docs/adr/0305-account-identity-trust-domain.md
  - https://www.rfc-editor.org/rfc/rfc7643.html
parent_task_id: STORY-029
type: task
ordinal: 63000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the common provisioning contract independently of interactive sign-in. Distinguish an enterprise directory entry from the oodhive account it may later be linked to.

**Covers:** [STORY-029](story-029%20-%20Synchronize-users-groups-and-memberships-from-my-enterprise.md), E1–E4. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)

References: [Account and trust domains](../../../../../../docs/adr/0305-account-identity-trust-domain.md) · [SCIM schema](https://www.rfc-editor.org/rfc/rfc7643.html)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Specify stable identifiers for people, groups and membership edges, a single authority per population, explicit association and conflict handling. Prove that equal email addresses alone make no link.
- [ ] #2 E2 - Specify update ordering, idempotency, completeness, explicit deactivation and reconciliation outcomes. Duplicate, incomplete or stale input cannot silently remove a population or undo a confirmed withdrawal.
<!-- AC:END -->
