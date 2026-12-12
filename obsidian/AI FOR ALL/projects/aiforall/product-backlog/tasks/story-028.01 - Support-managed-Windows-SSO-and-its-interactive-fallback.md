---
id: STORY-028.01
title: Support managed Windows SSO and its interactive fallback
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:52Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.02
documentation:
  - >-
    https://learn.microsoft.com/en-us/deployedge/microsoft-edge-security-identity
  - docs/adr/0417-browser-only-platform-user-access.md
parent_task_id: STORY-028
type: task
ordinal: 62000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Compare managed browser SSO through an enterprise provider with intranet integrated authentication. Identify a first supportable combination and the corresponding connector prerequisite.

**Covers:** [STORY-028](story-028%20-%20Reuse-my-managed-Windows-session-for-work-sign-in.md), E1–E3. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [Windows work sign-in](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-security-identity) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Record device, browser, provider and policy prerequisites, deployment burden and available evidence. Mark untested combinations unverified.
- [ ] #2 E2 - Deliver and demonstrate the selected SSO and interactive fallback journeys on an authorized managed environment, including first use and required local factors. Without that evidence the profile remains unqualified.
<!-- AC:END -->
