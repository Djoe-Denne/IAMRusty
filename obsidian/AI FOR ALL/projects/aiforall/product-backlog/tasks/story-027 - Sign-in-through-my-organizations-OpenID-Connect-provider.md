---
id: STORY-027
title: Sign in through my organization's OpenID Connect provider
status: Done
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-20T07:44:36Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - https://openid.net/specs/openid-connect-core-1_0.html
  - docs/contracts/oauthconnect-multi-instances.md
  - docs/contracts/enterprise-delivery.md
ordinal: 48000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a member, I want to use my company's OpenID Connect (OIDC) provider with the same account and second-factor rules as other work sign-ins.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-006](story-006%20-%20Create-an-oodhive-account-with-an-external-provider.md), [STORY-007](story-007%20-%20Sign-in-with-an-already-linked-external-provider.md)
- Technical work: [STORY-027.01](story-027.01%20-%20Bind-enterprise-OIDC-sign-in-to-the-organization-connection.md)

References: [OpenID Connect Core](https://openid.net/specs/openid-connect-core-1_0.html) · [Provider profiles](../../../../../../docs/contracts/oauthconnect-multi-instances.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - I select my organization's provider and return to my destination after it confirms my identity and oodhive completes the required checks.
- [x] #2 E2 - A changed email does not change my linked account. Identical subject identifiers from different issuers do not link accounts. First use offers explicit signup or linking.
- [x] #3 E3 - Cancellation, provider failure or an unconfirmed response opens no session. Signing in alone grants no organization membership, project access or administrative role.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.

E1: [hosted k6 50588054831](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588054831) on ec648a51, test merge 7ccaa3e5, CI producer 50587546628 attempt 1. Dex issued the identity using its synthetic upstream. Chromium confirmed Test, unlinked refusal, explicit linking, local TOTP, exact account at the requested destination, other-organization denial and logout. All 128 auth-work-ldap checks, sandbox, writer correlation, SAN restoration and cleanup passed. This run does not qualify a Windows device.

E2: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) confirmed unlinked refusal followed by explicit association. Native OAuthConnect and IAM tests in STORY-027.01 prove that a new email leaves the subject unchanged, an email cannot replace a subject, and equal subject strings at distinct issuers select different accounts.

E3: [auth-work-ldap on 683df573](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028) passed both navigation interruptions and a new confirmed OIDC sign-in. The writer and protected-resource checks showed no implicit organization grant. Native IAM and OAuthConnect independently rejected incorrect issuers and unconfirmed results.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered organization-scoped OIDC sign-in with explicit first use, stable issuer and subject, required local verification and safe interruption. Merged as 4188f1ff.
<!-- SECTION:FINAL_SUMMARY:END -->
