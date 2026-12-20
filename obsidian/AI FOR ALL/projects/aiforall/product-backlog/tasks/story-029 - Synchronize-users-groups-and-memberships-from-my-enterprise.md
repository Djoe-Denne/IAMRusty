---
id: STORY-029
title: Synchronize users, groups and memberships from my enterprise
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-20T00:53:18Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - https://www.rfc-editor.org/info/rfc4511/
  - https://www.rfc-editor.org/rfc/rfc7643.html
  - https://www.rfc-editor.org/rfc/rfc7644.html
  - docs/contracts/scim.md
ordinal: 50000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization administrator, I want to choose a read-only LDAP/AD connection or receive SCIM 2.0 updates so I can maintain the organization's directory without editing each entry twice.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Technical work: [STORY-029.01](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md), [STORY-029.02](story-029.02%20-%20Reconcile-read-only-LDAP-and-AD-directory-snapshots.md), [STORY-029.03](story-029.03%20-%20Receive-SCIM-2.0-user-and-group-provisioning.md)

References: [LDAP](https://www.rfc-editor.org/info/rfc4511/) · [SCIM schema](https://www.rfc-editor.org/rfc/rfc7643.html) · [SCIM protocol](https://www.rfc-editor.org/rfc/rfc7644.html)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - I can select one authoritative source per population. An overlapping source cannot silently take ownership. No changes are written back to the enterprise directory.
- [ ] #2 E2 - Users, groups and memberships reflect confirmed changes. Renames and duplicate deliveries do not create duplicates. Synchronization alone neither signs someone in nor silently links a personal account.
- [ ] #3 E3 - I can distinguish a successful synchronization from an incomplete one and see changes and unresolved entries. Missing data in a partial read is not a confirmed removal.
- [ ] #4 E4 - A synchronized identity can receive its intended access only after a trusted association with the correct person. Ambiguous matches remain unresolved, including identical email addresses.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
STORY-029.02 draft evidence: E1 has writer-level source conflict tests and a read-only OpenLDAP candidate; public authority selection remains unverified. E2 has reducer, PostgreSQL, and sealed OpenLDAP reader evidence; no deployed synchronization journey is qualified. E3 has reader-level incomplete detection; administrative visibility is pending. E4 still depends on trusted IAM association and explicit Hive access attribution. No parent acceptance criterion was changed or checked.

17a686b8: reuse the existing writer, ordered reducer and durable withdrawal rules. Add a private, source-bound SCIM 2.0 profile with retry receipts and conditional edits. Backend k6 E2E: required for provisioning and isolation. The provider observation cannot prove a Hive access decision.
<!-- SECTION:NOTES:END -->
