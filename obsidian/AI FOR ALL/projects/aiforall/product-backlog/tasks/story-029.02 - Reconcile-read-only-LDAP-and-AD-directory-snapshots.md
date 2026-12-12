---
id: STORY-029.02
title: Reconcile read-only LDAP and AD directory snapshots
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:52Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.01
documentation:
  - https://www.rfc-editor.org/info/rfc4511/
  - https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties
parent_task_id: STORY-029
type: task
ordinal: 64000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Read users, groups and memberships over an approved private connection. Specify supported directory variants and the limits of nested membership handling.

**Covers:** [STORY-029](story-029%20-%20Synchronize-users-groups-and-memberships-from-my-enterprise.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.01](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md)

References: [LDAP](https://www.rfc-editor.org/info/rfc4511/) · [Active Directory identifiers](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Verify initial and subsequent imports, renames, membership changes and explicit deactivation with representative LDAP and AD fixtures. Confirm no writes to the source directory.
- [ ] #2 E2 - Exercise partial reads, interruption and resumption. Only a complete authoritative snapshot can establish removal by absence. Report incomplete progress separately from success.
<!-- AC:END -->
