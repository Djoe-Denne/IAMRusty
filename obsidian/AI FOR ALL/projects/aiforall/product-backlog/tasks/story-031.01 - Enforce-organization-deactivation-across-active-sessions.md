---
id: STORY-031.01
title: Enforce organization deactivation across active sessions
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:53Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.02
  - STORY-029.03
  - STORY-030.01
documentation:
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/adr/0303-sentinel-sync-worker-fga.md
  - docs/adr/0417-browser-only-platform-user-access.md
parent_task_id: STORY-031
type: task
ordinal: 67000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the effective cutoff and apply the organization-specific block across protected services. Keep the personal account and unrelated organizations independent.

**Covers:** [STORY-031](story-031%20-%20Stop-a-departing-employees-access-to-my-organization.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.02](story-029.02%20-%20Reconcile-read-only-LDAP-and-AD-directory-snapshots.md), [STORY-029.03](story-029.03%20-%20Receive-SCIM-2.0-user-and-group-provisioning.md), [STORY-030.01](story-030.01%20-%20Attribute-effective-access-to-explicit-group-mappings.md)

References: [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md) · [Access projections](../../../../../../docs/adr/0303-sentinel-sync-worker-fga.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Demonstrate that after confirmed deactivation neither a pre-existing sign-in nor a new sign-in can use protected organization resources, even with direct privileges or delayed projections.
- [ ] #2 E2 - Verify the unaffected account and second organization, distinguish loss of group access from deactivation and prove that delayed updates do not reactivate the person.
- [ ] #3 E3 - Qualify both directory and SCIM inputs before delivery. Record the distinction between received, pending and effective withdrawal; an unavailable downstream must not be reported as completed.
<!-- AC:END -->
