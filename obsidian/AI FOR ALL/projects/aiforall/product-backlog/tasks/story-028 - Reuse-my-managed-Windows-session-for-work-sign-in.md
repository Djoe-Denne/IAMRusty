---
id: STORY-028
title: Reuse my managed Windows session for work sign-in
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
  - >-
    https://learn.microsoft.com/en-us/deployedge/microsoft-edge-security-identity
ordinal: 49000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a member on a supported managed Windows device, I want to use my existing work session after choosing work sign-in, without re-entering my work password when the environment permits.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-007](story-007%20-%20Sign-in-with-an-already-linked-external-provider.md)
- Technical work: [STORY-028.01](story-028.01%20-%20Support-managed-Windows-SSO-and-its-interactive-fallback.md)

References: [Windows work sign-in](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-security-identity)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - On a supported device, browser and provider combination, confirmed single sign-on (SSO) avoids the second password prompt. Additional proof is still required when policy demands it.
- [ ] #2 E2 - If silent SSO is unavailable, I can use interactive provider sign-in or another available method. A Windows username or device membership alone never opens a session.
- [ ] #3 E3 - First use still requires explicit linking or signup. Successful Windows SSO alone never merges accounts or grants organization access.
<!-- AC:END -->
