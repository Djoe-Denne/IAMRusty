---
id: STORY-026.01
title: Integrate oodhive-initiated SAML 2.0 browser sign-in
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:51Z'
updated_date: '2026-12-20T00:42:23Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.02
documentation:
  - https://www.oasis-open.org/standard/saml/
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - docs/contracts/enterprise-delivery.md
parent_task_id: STORY-026
type: task
ordinal: 60000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Support the oodhive-initiated browser journey with the selected direct or bridge boundary and an explicit provider trust configuration.

**Covers:** [STORY-026](story-026%20-%20Sign-in-through-my-organizations-SAML-provider.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.02](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)

References: [SAML 2.0](https://www.oasis-open.org/standard/saml/) · [Federated sign-in](../../../../../../docs/adr/0407-contrat-authn-federee-vendor-neutral.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Qualify the provider connection, stable identifier, request correlation, validity and trust-material rotation using an independent SAML fixture.
- [ ] #2 E2 - Exercise return navigation, linking, cancellation and unavailable or unverifiable results. Confirm that no work password is collected by oodhive and no session is created on failure.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.
<!-- SECTION:NOTES:END -->
