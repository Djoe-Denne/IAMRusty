---
id: STORY-027.01
title: Bind enterprise OIDC sign-in to the organization connection
status: Done
assignee: []
created_date: '2026-12-12T15:59:51Z'
updated_date: '2026-12-20T07:44:36Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.02
documentation:
  - https://openid.net/specs/openid-connect-core-1_0.html
  - docs/contracts/oauthconnect-multi-instances.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/contracts/enterprise-delivery.md
parent_task_id: STORY-027
type: task
ordinal: 61000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Evaluate reuse of the configured OIDC profile and keep provider identity separate from application authorization.

**Covers:** [STORY-027](story-027%20-%20Sign-in-through-my-organizations-OpenID-Connect-provider.md), E1–E3. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [OpenID Connect Core](https://openid.net/specs/openid-connect-core-1_0.html) · [Provider profiles](../../../../../../docs/contracts/oauthconnect-multi-instances.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Confirm the exact issuer and subject are used within the selected connection. Verify rename continuity, different issuers with equal subjects and explicit first-use linking.
- [x] #2 E2 - Qualify the browser return, required local checks and failed or cancelled sign-in using an independent OIDC provider fixture. No organization grant follows from authentication alone.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.

E1: [Vega browser qualification](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) required explicit linking. OAuthConnect oidc_authentication passed 30/30, including changed email and username with stable subject, and an independent subject sharing the same email. Native IAM work_connection_writer it-88381a1efbf641e589ac2fa4dbe4cd7b passed 23/23, including two distinct issuer registrations with the same subject and refusal of issuer substitution. The latter is a PostgreSQL test with arranged confirmed links. E2 still needs the navigation fault controls.

E2: [hosted k6 50594649028](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028), attempt 1, auth-work-ldap on 0ac8bfe9. Independent Dex, OAuthConnect and IAM exercised cancelled and unreachable OIDC navigation, a successful restart, refusal before explicit linking, local factor, return to the existing account and logout. The parent observed one OIDC link, zero additional grants and no open work sessions. SAN restoration and both cleanup receipts passed.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The connection-specific OIDC path shipped in PR #153. Independent issuer and subject fixtures, followed by deployed Chromium, verified the exact authority and admission rules.
<!-- SECTION:FINAL_SUMMARY:END -->
