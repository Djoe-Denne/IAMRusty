---
id: STORY-026
title: Sign in through my organization's SAML provider
status: Done
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-20T07:44:35Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - https://www.oasis-open.org/standard/saml/
  - docs/contracts/enterprise-delivery.md
ordinal: 47000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a member, I want to start in oodhive and authenticate at my organization's trusted SAML 2.0 provider without entering my work password in oodhive.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-006](story-006%20-%20Create-an-oodhive-account-with-an-external-provider.md), [STORY-007](story-007%20-%20Sign-in-with-an-already-linked-external-provider.md)
- Technical work: [STORY-026.01](story-026.01%20-%20Integrate-oodhive-initiated-SAML-2.0-browser-sign-in.md)

References: [SAML 2.0](https://www.oasis-open.org/standard/saml/)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - After I choose the connection, complete provider sign-in and satisfy the required local checks, I return to my original page or home.
- [x] #2 E2 - The same stable identity returns to my linked account after a name or email change. A first-time identity follows explicit signup or linking. An email match alone never links, moves or merges accounts.
- [x] #3 E3 - Cancellation, an unavailable provider or a response that cannot be verified for this connection and attempt opens no session. I can retry or choose another available method.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8: reuse the SP and issuer-scoped IAM flow. Backend k6 E2E: required for E1–E3 through auth-work-ldap with an independent SimpleSAMLphp IdP. Unverified until the deployed journey passes.

E1: [hosted k6 50588054831](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588054831) on ec648a51, test merge 7ccaa3e5, CI producer 50587546628 attempt 1. SimpleSAMLphp supplied the signed response. Chromium confirmed Test, refusal before linking, explicit association, local TOTP before any session, the requested account page, denial in the other organization and confirmed logout. All 128 auth-work-ldap checks, sandbox, writer correlation, SAN restoration and cleanup passed. Separate evidence covers attribute continuity and interruptions.

E2: the independent SimpleSAMLphp rotation test in STORY-026.01 preserved the stable subject across a mail change. [The deployed browser case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) refused the unlinked identity and required a separate owner confirmation before returning that person to the existing account. Only Nova's explicit signup created an account. No vendor credential was stored.

E3: [auth-work-ldap on 683df573](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028) passed the cancelled and unreachable SAML journeys before successful restart. No session remained and no rights were granted by the interrupted flows. The two abandoned attempts expired without new traffic. Independent protocol evidence is recorded in STORY-026.01.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered SAML sign-in, explicit association and local factors. The merged tree at 4188f1ff matches the qualified head. Provider or browser interruption leaves the user free to try again.
<!-- SECTION:FINAL_SUMMARY:END -->
