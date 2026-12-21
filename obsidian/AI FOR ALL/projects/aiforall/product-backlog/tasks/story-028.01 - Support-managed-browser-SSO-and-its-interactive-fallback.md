---
id: STORY-028.01
title: Support managed browser SSO and its interactive fallback
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:52Z'
updated_date: '2026-12-21T07:44:38Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.02
documentation:
  - >-
    https://learn.microsoft.com/en-us/deployedge/microsoft-edge-security-identity
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/contracts/enterprise-delivery.md
  - docs/services/work-connect.md
  - docs/guides/enterprise-setup.md
  - https://dexidp.io/docs/connectors/authproxy/
parent_task_id: STORY-028
type: task
ordinal: 62000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Compare managed browser SSO through an enterprise provider with intranet integrated authentication. Identify a first supportable combination and the corresponding connector prerequisite.

**Covers:** [STORY-028](story-028%20-%20Reuse-my-managed-work-session-for-sign-in.md), E1–E3. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [Integrated browser authentication](https://www.chromium.org/developers/design-documents/http-authentication/) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Record device, browser, provider and policy prerequisites, deployment burden and available evidence. Mark untested combinations unverified.
- [ ] #2 E2 - Deliver and demonstrate the selected SSO and interactive fallback journeys on an authorized managed environment, including first use and required local factors. Without that evidence the profile remains unqualified.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.

E1: recorded Windows 11, managed Edge, tenant-specific Entra registration and device policy requirements, deployment burden and evidence limits. E2 unverified: the available workstation is outside AD DS and no authorized managed identity environment has been provided.

PR #162: Backend k6 E2E: required. E2: The five work-session Playwright cases use a stateful loopback Twin. Microsoft Edge on a managed Entra device and a separate interactive control are still required. No authorized managed environment was available.

PR #162, E2. Backend k6 E2E: required. [Run 50698191666](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) used the deployed authorization-code flow with a synthetic Dex upstream for automatic return and a separate interactive consent control. It verified a failed navigation, a distinct password attempt, first-use refusal, explicit linking, local MFA and unrelated access denial. Five Playwright work-session cases also passed on the stateful Twin. The device-specific result remains unverified: the approved managed Windows, Edge and Entra environment was unavailable. The operator procedure records separate evidence for both controls.

Owner decision 2026-12-21: the qualification target is an isolated Samba AD domain and a managed browser using an existing domain session. Demonstrate fallback, first use, local factors and access boundaries. Previous Windows and Entra prerequisites describe a separate unverified combination. Backend k6 E2E: required for E2.
<!-- SECTION:NOTES:END -->
