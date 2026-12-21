---
id: STORY-025
title: Sign in with my Active Directory or LDAP account
status: Done
assignee: []
created_date: '2026-12-12T15:59:30Z'
updated_date: '2026-12-21T10:45:21Z'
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
  - https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
ordinal: 46000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a member, I want to sign in through my organization's directory without oodhive storing a copy of my directory password. The directory need not be publicly exposed.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-006](story-006%20-%20Create-an-oodhive-account-with-an-external-provider.md), [STORY-007](story-007%20-%20Sign-in-with-an-already-linked-external-provider.md)
- Technical work: [STORY-025.01](story-025.01%20-%20Integrate-Active-Directory-and-LDAP-sign-in.md)

References: [LDAP](https://www.rfc-editor.org/info/rfc4511/) · [Active Directory identifiers](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - I choose the configured connection. A confirmed work identity and all required oodhive checks, including applicable second factors, let me continue to my destination.
- [x] #2 E2 - Renaming my directory account preserves my link. Matching names or emails in different directories never identify me automatically. First use requires explicit signup or linking under STORY-005 to STORY-007.
- [x] #3 E3 - If the directory denies sign-in or cannot confirm it, this attempt opens no session. A separately available method remains subject to its own rules and the organization's access restrictions.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
LDAP reconciliation, 2026-12-18. Backend k6 E2E: required for E1-E3. E1 was demonstrated on OpenLDAP at 1df1c36b only. E2 rename, cross-directory separation and explicit first use, and E3 refusal, outage and alternate sign-in must be verified on the new candidate. See STORY-025.01 for the separate AD DS requirement and STORY-031.01 for effective withdrawal. The S01 denial in an unrelated organization is not evidence of deactivation.

PR #142, qualified application head 7dddde39: [hosted k6 50403352576](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576). E1 and E2 demonstrated for the OpenLDAP journey: selected work connection, required TOTP, requested destination, live ModifyDN preserving the original identity, identical names across two independent authorities, explicit signup and separate Link. E3 refusal, disabled identity, outage and password with MFA passed the OpenLDAP controls. Effective managed-organization withdrawal remains unverified under STORY-031.01. Keep this story open pending the Microsoft profile in STORY-025.01 and outstanding access evidence.

E3, OpenLDAP: [auth-work-ldap 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) passed all 202 checks on e68fbe79. Cancellation, disabled and denied binds and an unavailable directory opened no session. A separate password sign-in required the local factor. Fresh Altair sign-in could not undo either organization block. The independent AD DS profile still needs its own environment.

PR #162: Backend k6 E2E: required. E1–E3: The AD protocol journey uses an isolated LDAPS simulator with real WorkConnect, IAM, OAuthConnect and Hive. OpenLDAP remains a separate control. Actual Microsoft AD DS qualification remains Unverified.

PR #162, E1-E3. Backend k6 E2E: required. The [isolated campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) passed real OpenLDAP and the synthetic AD protocol profile. A linked employee retained the same account after rename. A same-name foreign identity, a deleted and recreated object and incomplete provider proof opened no session. The writer held no provider credentials. Keep this story open for the real Microsoft AD DS qualification in STORY-025.01.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. E1–E3: A verified work identity, explicit association and local factor reached the requested account. Disabled, out-of-scope, unavailable and conflicting identities opened no session. The IAM writer retained no upstream credentials.
<!-- SECTION:NOTES:END -->
