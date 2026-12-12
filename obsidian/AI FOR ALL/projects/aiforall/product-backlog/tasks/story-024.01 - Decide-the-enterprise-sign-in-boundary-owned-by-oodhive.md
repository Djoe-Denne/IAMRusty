---
id: STORY-024.01
title: Decide the enterprise sign-in boundary owned by oodhive
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:50Z'
labels:
  - enterprise
  - technical
dependencies: []
documentation:
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - docs/contracts/oauthconnect-multi-instances.md
  - docs/adr/0417-browser-only-platform-user-access.md
parent_task_id: STORY-024
type: spike
ordinal: 57000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Compare first-party protocol adapters with a small oodhive-operated LDAP/SAML-to-OIDC bridge. Preserve ownership of the journey, account linking and policy. Do not require an additional third-party identity server. Use maintained protocol libraries rather than custom cryptography.

**Covers:** [STORY-024](story-024%20-%20Configure-work-sign-in-for-my-organization.md), E1–E3. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)

References: [Federated sign-in](../../../../../../docs/adr/0407-contrat-authn-federee-vendor-neutral.md) · [Provider profiles](../../../../../../docs/contracts/oauthconnect-multi-instances.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Trace each supported journey to an owner and document what can be reused, what is missing and what remains unverified against a pinned revision, including the enterprise OIDC path.
- [ ] #2 E2 - Compare interoperability, deployment footprint, upgrade burden, library maintenance, operational cost and failure isolation. Record a proposed decision and unresolved choices before implementing either option.
<!-- AC:END -->
