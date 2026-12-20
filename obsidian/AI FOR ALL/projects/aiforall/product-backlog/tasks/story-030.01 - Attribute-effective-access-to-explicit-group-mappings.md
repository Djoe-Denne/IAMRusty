---
id: STORY-030.01
title: Attribute effective access to explicit group mappings
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:53Z'
updated_date: '2026-12-20T01:27:47Z'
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
- [ ] #1 E1 - Verify administrative scope, preview and explicit confirmation of mappings. Unknown and unmapped groups grant nothing, including groups with privileged names.
- [ ] #2 E2 - Exercise overlapping mappings, direct grants, renamed groups and removal of the final supporting grant. Verify the resulting organization and project decisions for each source.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Hive uses an exact administrator grant, version-bound preview, explicit confirmation and live directory facts. Backend k6 E2E: required for each example including the effective project decision. No acceptance result inferred from the design.
<!-- SECTION:NOTES:END -->
