---
id: STORY-032.02
title: Apply the selected encryption mode during organization creation
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:54Z'
updated_date: '2026-12-20T03:18:45Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.01
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-032
type: task
ordinal: 69000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Make the protection choice explicit and distinguish organization setup from readiness to accept protected content.

**Covers:** [STORY-032](story-032%20-%20Choose-who-controls-encryption-when-I-create-an-organization.md), E1–E4. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-032.01](story-032.01%20-%20Define-organization-encryption-coverage-and-recovery-boundaries.md)

References: [Cryptographic qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Verify the three choices through the creation API and UI. Record who controls the key and show the actual effective state, including incomplete external setup.
- [ ] #2 E2 - Prove failed setup and repeated submission cannot admit unprotected writes, silently change mode or create duplicate organizations. Specify the readiness condition for the first protected write in each mode.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E2). The deployed gateway, owner creation transaction, replay check, and current protection status need the browser-bound entry point.
<!-- SECTION:NOTES:END -->
