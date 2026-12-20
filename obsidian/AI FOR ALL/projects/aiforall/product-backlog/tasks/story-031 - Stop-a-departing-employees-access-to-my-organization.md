---
id: STORY-031
title: Stop a departing employee's access to my organization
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
- [x] #1 E1 - Once deactivation or removal from the authoritative population is confirmed, the next protected action in this organization is denied, including actions using manually granted or inherited rights.
- [x] #2 E2 - Signing in another way does not restore access to the blocked organization. The person's account and access to unrelated organizations remain usable under their own rules.
- [x] #3 E3 - An incomplete import, an outage or departure from a single group does not deactivate the person. A confirmed deactivation takes precedence over any group mapping.
- [x] #4 E4 - An administrator can tell whether access withdrawal has taken effect. Queuing a change alone does not count as completion.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required. Prove a current denial on the same bound session and on a fresh authentication, with independent organization access and a separate recovery decision.

E1, E2 and E4: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) observed current denials after each authoritative input and the administrator's effective status. The original account could still sign in through Altair and read the control organization. Affected organization and project access stayed blocked. A missing source read is being qualified separately.

E3: [auth-work-ldap on 65d896b0](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325) preserved direct access through the incomplete cut and differentiated loss of group support from deactivation. A complete sealed withdrawal and a separate SCIM deactivation denied protected actions by existing sessions and alternate sign-in. A later positive record did not override the block. The hosted revision must be refreshed after the base change.

All deployed directory and SCIM withdrawal examples passed on [c8708cc0](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728). STORY-031.01 records writer and outage controls. The rendered status and recovery interface still awaits user review.

2026-12-20: The owner approved the synthetic withdrawal status and recovery views. The [deployed campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50627584517) on merge 848a539b confirmed three withdrawals, one independently approved recovery, refusal through alternate sign-in, and continuity during an incomplete import.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Confirmed withdrawal blocks direct and mapped access in the selected organization. Incomplete imports preserve the prior decision. Recovery requires fresh evidence and explicit approval.
<!-- SECTION:FINAL_SUMMARY:END -->
