---
id: STORY-026
title: Sign in through my organization's SAML provider
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-20T00:41:43Z'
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
- [ ] #1 E1 - After I choose the connection, complete provider sign-in and satisfy the required local checks, I return to my original page or home.
- [ ] #2 E2 - The same stable identity returns to my linked account after a name or email change. A first-time identity follows explicit signup or linking. An email match alone never links, moves or merges accounts.
- [ ] #3 E3 - Cancellation, an unavailable provider or a response that cannot be verified for this connection and attempt opens no session. I can retry or choose another available method.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8: reuse the SP and issuer-scoped IAM flow. Backend k6 E2E: required for E1–E3 through auth-work-ldap with an independent SimpleSAMLphp IdP. Unverified until the deployed journey passes.
<!-- SECTION:NOTES:END -->
