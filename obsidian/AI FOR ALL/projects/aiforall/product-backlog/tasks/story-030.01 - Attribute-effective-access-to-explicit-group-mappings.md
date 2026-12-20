---
id: STORY-030.01
title: Attribute effective access to explicit group mappings
status: Done
assignee: []
created_date: '2026-12-12T15:59:53Z'
updated_date: '2026-12-20T06:29:08Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.01
documentation:
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/adr/0303-sentinel-sync-worker-fga.md
  - docs/adr/0423-managed-directory-decisions.md
parent_task_id: STORY-030
type: task
ordinal: 66000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Retain the reasons for each effective grant so one source can be removed without deleting independent access.

**Covers:** [STORY-030](story-030%20-%20Assign-organization-and-project-access-through-explicit-group-rules.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.01](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md)

References: [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md) · [Access projections](../../../../../../docs/adr/0303-sentinel-sync-worker-fga.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Verify administrative scope, preview and explicit confirmation of mappings. Unknown and unmapped groups grant nothing, including groups with privileged names.
- [x] #2 E2 - Exercise overlapping mappings, direct grants, renamed groups and removal of the final supporting grant. Verify the resulting organization and project decisions for each source.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Hive uses an exact administrator grant, version-bound preview, explicit confirmation and live directory facts. Backend k6 E2E: required for each example including the effective project decision. No acceptance result inferred from the design.

E1–E2: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) required inert names and previews, rejected unknown groups and stale approval, then exercised confirmed organization and project rules. Renaming preserved the group ID. One remaining rule retained access, the last membership removal withdrew the project grant, and the independent manual permission remained. A subsequent deactivation removed both. Native Hive and Manifesto checks cover cached permissions and project decisions.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Confirmed mappings retain each independent source of effective access. Neither display names nor previews confer privileges.
<!-- SECTION:FINAL_SUMMARY:END -->
