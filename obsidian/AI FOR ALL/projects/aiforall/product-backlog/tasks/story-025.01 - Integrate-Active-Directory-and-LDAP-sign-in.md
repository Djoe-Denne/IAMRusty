---
id: STORY-025.01
title: Integrate Active Directory and LDAP sign-in
status: Done
assignee: []
created_date: '2026-12-12T15:59:51Z'
updated_date: '2026-12-21T10:45:21Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.02
documentation:
  - https://www.rfc-editor.org/info/rfc4511/
  - https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
parent_task_id: STORY-025
type: task
ordinal: 59000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Use the approved connection boundary to support private-directory deployments without requiring a public directory or storing a copy of an employee's password.

**Covers:** [STORY-025](story-025%20-%20Sign-in-with-my-Active-Directory-or-LDAP-account.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [LDAP](https://www.rfc-editor.org/info/rfc4511/) · [Active Directory identifiers](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties) · [Federated sign-in](../../../../../../docs/adr/0407-contrat-authn-federee-vendor-neutral.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Qualify one AD and one LDAP profile using isolated fixtures. Demonstrate stable directory-scoped identifiers across rename and distinguish identical names in two authorities.
- [x] #2 E2 - Verify successful continuation and local factor checks, and confirm no session on refusal, disabled directory identity or provider unavailability.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
S01 / PR #132 (partial). Backend k6 E2E: required. The OpenLDAP reference path uses the compiled Web application, the public gateway, IAM, OAuthConnect and WorkConnect. The auth-work-ldap case requires explicit association, a real local factor and independent Hive decisions on one session. Check the [PR qualification record](https://github.com/Djoe-Denne/IAMRusty/pull/132) for the exact revision and verdict. Unverified by this slice: AD, live rename, identical names across two directory authorities, disabled directory identity and a deployed directory outage. Keep both acceptance criteria open.

S01 evidence - [auth-work-ldap, hosted k6 50331972404](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404) passed all 41 checks on 1df1c36b. OpenLDAP sign-in returned to the requested page after local TOTP. Cancellation, wrong directory password, unlinked identity and revocation during MFA produced no session. The writer confirmed one link, one factor, no delegated credentials and no open session after logout. AD, rename, equal names across directory authorities, disabled identity and an outage during linked sign-in remain unverified.

LDAP continuation from 7fa50082 (partial). Backend k6 E2E: required for E1-E2. The auth-work-ldap extension uses separate Orion and Nova OpenLDAP authorities with equal login names, live ModifyDN, disabled-account refusal, isolated endpoint withdrawal, restoration, and independent MFA attempts. Exact-head deployed result: Unverified. Native WorkConnect protocols passed for e2e612c2 source changes. Neither OpenLDAP fixture is Microsoft AD DS. A dedicated AD trust profile and approved isolated Microsoft environment remain required; do not close either criterion from LDAP alone.

Owner decision 2026-12-18: use a dedicated read-only search credential per Microsoft AD DS connection, rotated by the operator. Require scoped verified LDAPS, UPN or sAMAccountName selection, authentication bound to the immutable objectGUID and post-bind verification. No isolated Microsoft target is available. Actual AD DS E1/E2 remain blocked; preserve this qualification requirement separately from OpenLDAP.

PR #142, qualified application head 7dddde39: [hosted k6 50403352576](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576) passed 108/108 auth-work-ldap checks. E2 continuation and local factor checks, wrong password, disabled identity, linked outage without a session and independent password/TOTP fallback verified on deployed OpenLDAP. SAN restoration and both cleanup gates passed. E1 remains partially blocked: live rename and equal names across isolated OpenLDAP directories passed, but no isolated Microsoft AD DS target was available. The approved AD adapter and reader rotation tests are not Microsoft qualification. Repeat the directory cases against AD DS before closure.

PR #162: Backend k6 E2E: required. E1–E2: Native ad_contract client checks pass with a temporary CA, both name forms, rename, disabled and out-of-scope identities, post-bind GUID change, SID mismatch, name-only refusal and reader rotation. The first hosted attempt stopped at bridge startup; the corrected template now requires the people OU. A real Microsoft DC is still required.

PR #162, E1/E2. Backend k6 E2E: required. [Run 50698191666](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) passed auth-work-ad-contract (68/68) and auth-work-ldap (217/217) on merge 35611763. The isolated LDAPS peer exercised the real WorkConnect client, explicit linking, GUID continuity across rename, UPN and short login, a changed GUID on the second lookup, same-name isolation, disabled and replacement accounts, outage and local MFA. A mutable name or mismatched SID was refused. E1 remains unverified on an actual Microsoft controller. Follow the isolated qualification procedure in docs/guides/enterprise-setup.md.

Owner decision 2026-12-21: the AD target for E1 is an isolated Samba AD domain. Keep an independent OpenLDAP control, verified LDAPS, a dedicated reader, GUID-bound sign-in, proof of the bound SID and a second scoped lookup. Microsoft-specific interoperability remains unverified. Backend k6 E2E: required for E1–E2.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. E1: Samba AD over verified LDAPS and a separate OpenLDAP authority passed. The same GUID survives an in-scope rename and move. A matching name in another authority and a recreated account require separate links. Native tests reject wrong Who Am I domain, account and OID. Microsoft interoperability remains unverified.
<!-- SECTION:NOTES:END -->
