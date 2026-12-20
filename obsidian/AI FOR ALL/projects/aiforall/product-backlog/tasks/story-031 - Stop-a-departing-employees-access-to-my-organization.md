---
id: STORY-031
title: Stop a departing employee's access to my organization
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:32Z'
updated_date: '2026-12-20T02:00:38Z'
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
  - docs/adr/0417-browser-only-platform-user-access.md
ordinal: 52000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization administrator, I want a confirmed enterprise deactivation to block all of that person's access to this organization, including access from a session already open.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-015](story-015%20-%20Resolve-my-community-responsibilities-before-deleting-my-account.md), [STORY-017](story-017%20-%20Plan-my-responsibilities-across-organizations-and-projects.md)
- Technical work: [STORY-031.01](story-031.01%20-%20Enforce-organization-deactivation-across-active-sessions.md)

References: [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Once deactivation or removal from the authoritative population is confirmed, the next protected action in this organization is denied, including actions using manually granted or inherited rights.
- [ ] #2 E2 - Signing in another way does not restore access to the blocked organization. The person's account and access to unrelated organizations remain usable under their own rules.
- [ ] #3 E3 - An incomplete import, an outage or departure from a single group does not deactivate the person. A confirmed deactivation takes precedence over any group mapping.
- [ ] #4 E4 - An administrator can tell whether access withdrawal has taken effect. Queuing a change alone does not count as completion.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required. Prove a current denial on the same bound session and on a fresh authentication, with independent organization access and a separate recovery decision.
<!-- SECTION:NOTES:END -->
