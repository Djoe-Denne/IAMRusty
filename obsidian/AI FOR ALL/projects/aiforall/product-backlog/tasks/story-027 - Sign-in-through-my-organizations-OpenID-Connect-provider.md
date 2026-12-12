---
id: STORY-027
title: Sign in through my organization's OpenID Connect provider
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-12T16:00:13Z'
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
- [ ] #1 E1 - I select my organization's provider and return to my destination after it confirms my identity and oodhive completes the required checks.
- [ ] #2 E2 - A changed email does not change my linked account. Identical subject identifiers from different issuers do not link accounts. First use offers explicit signup or linking.
- [ ] #3 E3 - Cancellation, provider failure or an unconfirmed response opens no session. Signing in alone grants no organization membership, project access or administrative role.
<!-- AC:END -->
