---
id: STORY-029.03
title: Receive SCIM 2.0 user and group provisioning
status: Done
assignee: []
created_date: '2026-12-12T15:59:53Z'
updated_date: '2026-12-20T06:29:07Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.01
documentation:
  - https://www.rfc-editor.org/rfc/rfc7643.html
  - https://www.rfc-editor.org/rfc/rfc7644.html
  - docs/contracts/scim.md
parent_task_id: STORY-029
type: task
ordinal: 65000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define an interoperable SCIM service-provider profile for organization-scoped enterprise pushes, distinct from work sign-in.

**Covers:** [STORY-029](story-029%20-%20Synchronize-users-groups-and-memberships-from-my-enterprise.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.01](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md)

References: [SCIM schema](https://www.rfc-editor.org/rfc/rfc7643.html) · [SCIM protocol](https://www.rfc-editor.org/rfc/rfc7644.html)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Document supported User and Group operations. Verify create, update, membership removal, deactivation and removal with an independent provisioning client.
- [x] #2 E2 - Prove equivalent final state after repeated or reordered deliveries, safe conflict reporting and isolation of organizations. No global account deletion or implicit association follows from a provisioning request.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
17a686b8: reuse the existing writer, ordered reducer and durable withdrawal rules. Add a private, source-bound SCIM 2.0 profile with retry receipts and conditional edits. Backend k6 E2E: required for provisioning and isolation. The provider observation cannot prove a Hive access decision.

Native protocols it-fa42e108e2cb429eb7cdeb3ad8a623b3: 12/12 passed. The independent HTTPS client covers conditional writes, conflicts, deletion and isolation. PostgreSQL observes a blocked positive update, a retired permit, rejection of a different reviewer and the committed administrative recovery. Deployed correlation remains open.

E1–E2: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527), e68fbe79 tested as afea7257. Two independent SCIM clients exercised User and Group writes, ETag conflicts, atomic invalid changes, direct membership removal, deactivation, deletion, identical labels, exact retry and conflicting retry. The writer counted 15 changes. Old updates were refused after newer state. WorkConnect's ordered publication and restart tests additionally cover gaps. The same account remained usable after deletion. See docs/contracts/scim.md.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Scoped SCIM 2.0 provisioning has independent client, writer and authorization evidence. Explicit trusted correlation is required before a provisioned person can receive mapped access.
<!-- SECTION:FINAL_SUMMARY:END -->
