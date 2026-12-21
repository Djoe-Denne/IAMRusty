---
id: STORY-028
title: Reuse my managed work session for sign-in
status: Done
assignee: []
created_date: '2026-12-12T15:59:31Z'
updated_date: '2026-12-21T10:45:22Z'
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
  - docs/contracts/enterprise-delivery.md
  - https://www.chromium.org/developers/design-documents/http-authentication/
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
ordinal: 49000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a member using a supported managed browser, I want to use my existing work session after choosing work sign-in, without re-entering my work password when the environment permits.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-007](story-007%20-%20Sign-in-with-an-already-linked-external-provider.md)
- Technical work: [STORY-028.01](story-028.01%20-%20Support-managed-browser-SSO-and-its-interactive-fallback.md)

References: [Integrated browser authentication](https://www.chromium.org/developers/design-documents/http-authentication/)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - On a supported device, browser and provider combination, confirmed single sign-on (SSO) avoids the second password prompt. Additional proof is still required when policy demands it.
- [x] #2 E2 - If silent SSO is unavailable, I can use interactive provider sign-in or another available method. A username or device membership alone never opens a session.
- [x] #3 E3 - First use still requires explicit linking or signup. Successful SSO alone never merges accounts or grants organization access.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.

PR #162: Backend k6 E2E: required. E1–E3: Playwright covers automatic and interactive provider returns, local MFA before session establishment, first-use guidance and an independent password sign-in after cancellation. These are synthetic browser controls. Managed Windows remains Unverified.

PR #162, E1-E3. Backend k6 E2E: required. The [deployed provider controls](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) passed automatic and interactive OIDC return through the gateway. The synthetic user could not skip explicit linking, local MFA or the organization access decision. An unavailable provider left the separate password option usable. None of these results establishes reuse of a Windows work session. The three managed-device examples remain unverified pending STORY-028.01.

Owner decision 2026-12-21: qualify a managed browser with a pre-existing Samba AD domain session and an interactive control. This supersedes the requirement for a Microsoft organization, tenant and managed Windows device. Vendor-specific combinations require separate evidence. Backend k6 E2E: required for E1–E3; retain the Playwright journeys.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. E1–E3: The existing work session avoided another work password prompt. First use required linking; local MFA and current organization permissions remained in force. After ticket removal, the same person used a separate password and local factor. Six Playwright journeys independently exercised Web behavior against the contract Twin.
<!-- SECTION:NOTES:END -->
