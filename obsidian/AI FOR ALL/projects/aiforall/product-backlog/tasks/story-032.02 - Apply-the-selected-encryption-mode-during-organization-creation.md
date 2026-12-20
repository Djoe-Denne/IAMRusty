---
id: STORY-032.02
title: Apply the selected encryption mode during organization creation
status: Done
assignee: []
created_date: '2026-12-12T15:59:54Z'
updated_date: '2026-12-20T15:21:48Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.01
documentation:
  - docs/contracts/organization-custody.md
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

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Verify the three choices through the creation API and UI. Record who controls the key and show the actual effective state, including incomplete external setup.
- [x] #2 E2 - Prove failed setup and repeated submission cannot admit unprotected writes, silently change mode or create duplicate organizations. Specify the readiness condition for the first protected write in each mode.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E2). The deployed gateway, owner creation transaction, replay check, and current protection status need the browser-bound entry point.

The [deployed custody case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) verified all three explicit modes, setup-required state, blocked first project and a positively checked key before use. Native organization_custody (it-7982c202b1cf4173b0e3b8127741e6f1) concurrently submitted the same creation intent. The browser automation exercised all choices and retry with synthetic material. The human visual review and a fresh merged-base qualification remain open.

2026-12-20: The owner approved the synthetic screens for the three choices, confirmation, retry and setup. The [hosted campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565) passed the creation, replay, setup and first-write controls and final revision validation on merge c36ea9a9.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Creation records one immutable choice and reuses the original intent on retry. A missing or failed key setup blocks protected writes without selecting a weaker mode.
<!-- SECTION:FINAL_SUMMARY:END -->
