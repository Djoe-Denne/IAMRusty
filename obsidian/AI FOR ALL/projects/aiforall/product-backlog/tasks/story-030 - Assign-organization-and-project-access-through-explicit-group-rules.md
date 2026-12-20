---
id: STORY-030
title: Assign organization and project access through explicit group rules
status: Done
assignee: []
created_date: '2026-12-12T15:59:32Z'
updated_date: '2026-12-20T15:21:47Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/adr/0423-managed-directory-decisions.md
ordinal: 51000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization administrator, I want to associate a synchronized group with specific rights that I am allowed to grant, so members get only the access I intended.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Technical work: [STORY-030.01](story-030.01%20-%20Attribute-effective-access-to-explicit-group-mappings.md)

References: [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - A new group named Administrators grants nothing by its name. Without an explicit rule, group membership alone grants no rights.
- [x] #2 E2 - I can review the scope and effect of a rule before confirming it. A member of the mapped Research group receives only the specified access within this organization.
- [x] #3 E3 - Leaving a group or removing a rule withdraws only access justified by that source. An independent manual grant or a second matching rule remains effective unless the person is deactivated.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Hive uses an exact administrator grant, version-bound preview, explicit confirmation and live directory facts. Backend k6 E2E: required for each example including the effective project decision. No acceptance result inferred from the design.

E1–E3 verified in [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) and the administrative Web tests. The Administrators label was inert, a stale preview was refused after rename, and the actual organization and Manifesto decisions followed independent support. See STORY-030.01. Rendered review of the directory administration screens is pending.

The [current directory proof](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728) passed on c8708cc0, including explicit confirmation, stale preview refusal and independent grant support. The rendered administration interface still awaits user review.

2026-12-20: The owner approved the directory administration gallery, including rule preview and active rules, using synthetic accounts and responses. The [deployed directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50627584517) on merge 848a539b independently verified the explicit mapping, stale preview refusal and overlapping access paths.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Group names grant nothing by themselves. Administrators review and confirm the exact rule. Removing one source of access preserves independent grants unless the person is deactivated.
<!-- SECTION:FINAL_SUMMARY:END -->
