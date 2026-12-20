---
id: STORY-024.02
title: Manage organization connections and explicit account links
status: Done
assignee: []
created_date: '2026-12-12T15:59:51Z'
updated_date: '2026-12-20T06:29:05Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-024.01
documentation:
  - docs/adr/0305-account-identity-trust-domain.md
  - docs/adr/0417-browser-only-platform-user-access.md
parent_task_id: STORY-024
type: task
ordinal: 58000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Give authorized administrators a test-before-enable workflow. Keep the work connection separate from the person's account, group mappings and organization membership.

**Covers:** [STORY-024](story-024%20-%20Configure-work-sign-in-for-my-organization.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-024.01](story-024.01%20-%20Decide-the-enterprise-sign-in-boundary-owned-by-oodhive.md)

References: [Account and trust domains](../../../../../../docs/adr/0305-account-identity-trust-domain.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Prove configuration, test, enable and disable operations are scoped to one organization. Failed validation or an unauthorized change leaves the active configuration intact.
- [x] #2 E2 - Verify the shared signup and linking rules of STORY-005, STORY-006 and STORY-007, including recent account proof, confirmation by the provider, any required second factor and conflict guidance without automatic reassignment.
- [x] #3 E3 - Demonstrate that authentication alone grants no organizational rights and that an organization block survives use of a different sign-in method.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
S01 / PR #132 (partial). Backend k6 E2E: required for E1-E3. Native tests cover the IAM writer, candidate Test, explicit Link, withdrawal between preview and confirmation, exact cancellation and stale operation rejection. The composed IAM HTTP witness uses an isolated connector. Hive requires both current writer authority and a fresh OpenFGA check. See docs/contracts/organization-connections.md. Deployed gates: auth-work-organizations and auth-work-ldap on the exact candidate. Enterprise signup and organization-wide blocking after alternate sign-in remain Unverified; STORY-031.01 owns the latter. No implicit grant or account creation.

S01 evidence - [hosted k6 50331972404](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50331972404) on 1df1c36b. Both organization projections and all 12 auth-work-organizations checks passed. Chromium verified an inactive draft, real candidate Test, activation, recent owner authentication, explicit Link, withdrawal during MFA and authorization in only the permitted organization. The writers confirmed no additional account or grant. This covers the LDAP slice. Full lifecycle and signup coverage, and blocking the same principal after alternate sign-in (STORY-031.01), remain open.

LDAP continuation from 7fa50082 (partial). Backend k6 E2E: required for E1-E3. E1: Web organization administration, scoped choices after creation, Test return, independent activation, suspension, recovery, rollback and terminal revocation. E2: explicit LDAP Signup and guided Link, first-winner Login fencing and expiry cleanup. See docs/contracts/organization-connections.md and ops/tests/k6/scenarios/auth/work-ldap.js. Browser fixtures and native tests are not deployed evidence. Unverified pending exact-head hosted qualification and owner UI review. E3 remains blocked by STORY-031.01; member denial is not effective withdrawal. Do not mark Done.

Owner validated the rendered administration and signup views on 2026-12-18 (84 synthetic browser captures across three profiles, mobile and desktop). Native composed IAM HTTP evidence includes explicit Signup, a retained cookie after logout, terminal conflict handling, simultaneous Login finalization against PostgreSQL and preserved winner admission. The outgoing OAuthConnect collaborator is isolated in that fixture. Deployed k6 and effective withdrawal evidence remain separate.

PR #142, qualified application head 7dddde39: [hosted k6 50403352576](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576) and [CI 50400442926 attempt 2](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50400442926/attempts/2). E1: verified scoped administration, failed candidate isolation, stale-write refusal, restoration, retest and member denial. E2: the LDAP profile supplies no provider email. Verified explicit signup and cancellation, unverified manual address, separate recent-account Link and confirmation, local TOTP and independent attempts. Composed IAM enterprise_signup_http.rs and enterprise_login_http.rs and Web browser-binding.spec.ts cover conflicts, guided verification, reauthentication and winner preservation. No implicit reassignment. E3 remains open: no implicit grant was observed, but STORY-031.01 must prove effective withdrawal of previously held rights after alternate login and with stale projections.

E3: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) on e68fbe79, test merge afea7257. Signup granted no rights. A separate owner action granted read access. After authoritative withdrawal both existing and independently authenticated alternate sessions were refused in the affected organizations. The third organization's grant remained usable. Native Hive organization_api_tests also exercised a previously cached permission.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Scoped connections and explicit links now have deployed evidence for both first use and withdrawal across sign-in methods. Identity alone does not grant organization access.
<!-- SECTION:FINAL_SUMMARY:END -->
