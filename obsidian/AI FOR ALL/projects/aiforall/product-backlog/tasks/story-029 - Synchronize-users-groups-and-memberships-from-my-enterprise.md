---
id: STORY-029
title: Synchronize users, groups and memberships from my enterprise
status: Done
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-21T10:45:23Z'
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
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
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
- [x] #1 E1 - I can select one authoritative source per population. An overlapping source cannot silently take ownership. No changes are written back to the enterprise directory.
- [x] #2 E2 - Users, groups and memberships reflect confirmed changes. Renames and duplicate deliveries do not create duplicates. Synchronization alone neither signs someone in nor silently links a personal account.
- [x] #3 E3 - I can distinguish a successful synchronization from an incomplete one and see changes and unresolved entries. Missing data in a partial read is not a confirmed removal.
- [x] #4 E4 - A synchronized identity can receive its intended access only after a trusted association with the correct person. Ambiguous matches remain unresolved, including identical email addresses.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
STORY-029.02 draft evidence: E1 has writer-level source conflict tests and a read-only OpenLDAP candidate; public authority selection remains unverified. E2 has reducer, PostgreSQL, and sealed OpenLDAP reader evidence; no deployed synchronization journey is qualified. E3 has reader-level incomplete detection; administrative visibility is pending. E4 still depends on trusted IAM association and explicit Hive access attribution. No parent acceptance criterion was changed or checked.

17a686b8: reuse the existing writer, ordered reducer and durable withdrawal rules. Add a private, source-bound SCIM 2.0 profile with retry receipts and conditional edits. Backend k6 E2E: required for provisioning and isolation. The provider observation cannot prove a Hive access decision.

E1, E2 and E4: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527), 202/202 auth-work-ldap checks. Three populations used distinct bindings, overlapping ownership was refused, two sealed read-only LDAP generations and 15 SCIM changes were observed, and an unresolved identity remained unassociated until the exact trusted correlation. The next run adds an interrupted export and a separate read of the previous effective state for E3.

E3: [auth-work-ldap on 65d896b0](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325) distinguished incomplete and completed imports with different writer and authorization outcomes. The administrative Web test also covers unresolved counts and the incomplete state. The proof covers OpenLDAP, with Microsoft qualification still open in STORY-029.02. The base advanced during the hosted campaign.

The independent revision check and all 470 checks passed in [50599380728](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728) after updating the base. The tested OpenLDAP and SCIM results are distinct from the pending Microsoft AD DS qualification.

2026-12-20: The owner approved the directory screens, including incomplete import, rule preview and recovery, using synthetic data. The [directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50627584517) passed the OpenLDAP and SCIM checks. Microsoft AD DS remains open in STORY-029.02.

PR #162: Backend k6 E2E: required. E1–E4: Playwright covers an incomplete Active Directory import with the prior publication visible until a successful retry. The native sealed reader and the new AD-shaped hosted fixture remain separate from real Microsoft AD DS evidence.

PR #162, E1-E4. Backend k6 E2E: required. [Run 50698191666](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) passed the independent OpenLDAP and SCIM case (three managed sources, 15 SCIM changes, two sealed publications, three withdrawals and one recovery) and the separate simulated AD case. An incomplete read preserved the previous revision and access; only the resumed complete snapshot withdrew the mapped permission. The employee retained access in the unrelated organization. The Microsoft domain controller requirement in STORY-029.02 remains open.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. E1–E4: Sealed Samba AD and OpenLDAP imports and conditional SCIM provisioning passed. A confirmed rule produced access. An incomplete read preserved it until the completed revision established withdrawal. The existing session lost access only in the affected organization.
<!-- SECTION:NOTES:END -->
