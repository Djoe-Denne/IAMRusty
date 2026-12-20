---
id: STORY-024
title: Configure work sign-in for my organization
status: Done
assignee: []
created_date: '2026-12-12T15:59:30Z'
updated_date: '2026-12-20T06:29:05Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - docs/adr/0305-account-identity-trust-domain.md
ordinal: 45000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization administrator, I want to test and enable a work sign-in connection for my organization so that members can choose the right service.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md)
- Technical work: [STORY-024.01](story-024.01%20-%20Decide-the-enterprise-sign-in-boundary-owned-by-oodhive.md), [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [Federated sign-in](../../../../../../docs/adr/0407-contrat-authn-federee-vendor-neutral.md) · [Account and trust domains](../../../../../../docs/adr/0305-account-identity-trust-domain.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - I can name and test an Active Directory/LDAP, SAML 2.0 or OpenID Connect connection before enabling it. An unsuccessful test leaves the working configuration intact.
- [x] #2 E2 - When I enable a verified connection, eligible people can select it for this organization. Disabling it stops new sign-ins through that connection without changing another organization's options.
- [x] #3 E3 - A member without the required administrative permission cannot change the connection. Testing it neither links a personal account nor grants a role.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
LDAP reconciliation, 2026-12-18. Backend k6 E2E: required for E1-E3. STORY-024.01 is Done. STORY-024.02 adds the Web lifecycle; the S01 result covers only the first LDAP Test and activation. E1 failed replacement, E2 suspension and scope isolation, E3 active read-only member denial and side-effect-free Test require independent deployed evidence. User review remains open. Do not infer native OIDC or SAML completion from this work.

PR #142, qualified application head 7dddde39: [hosted k6 50403352576](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576) passed 368 checks including 108 for auth-work-ldap. E2: scoped discovery, suspension, fresh Test, reactivation and terminal revocation, with the independent choice preserved. See also IAM work_connection_writer for two-organization discovery and revocation isolation. E3: Test-only writer observation, actual read grant, successful member read, denied suspension and unchanged active version. E1 passed for OpenLDAP including failed replacement; other advertised profiles are not qualified. Partial delivery; STORY-024.02 remains open.

E1: [hosted k6 50588054831](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588054831) on ec648a51, test merge 7ccaa3e5, CI producer 50587546628 attempt 1. All 128 auth-work-ldap checks passed. Chromium named and tested separate OpenLDAP, SimpleSAMLphp and Dex registrations before activation. A failed replacement preserved the active directory revision. Pending tests did not activate connections. The parent confirmed no account, link or grant was created by Test. Microsoft AD DS qualification and the alternative-login block are tracked independently in STORY-025.01 and STORY-024.02.

The [combined deployment](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) confirmed all three configured protocol paths and preserved organization isolation after an alternate login. The directory protocol control is OpenLDAP. Product-specific Microsoft qualification is tracked under STORY-025.01 and STORY-028.01.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Administrators can name, test, enable and disable directory, SAML and OIDC connections. Failed replacements preserve working choices. Tests create no membership or link.
<!-- SECTION:FINAL_SUMMARY:END -->
