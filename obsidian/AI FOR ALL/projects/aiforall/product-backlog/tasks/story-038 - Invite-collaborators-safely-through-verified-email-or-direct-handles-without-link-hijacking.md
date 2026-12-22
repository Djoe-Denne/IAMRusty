---
id: STORY-038
title: >-
  Invite collaborators safely through verified email or direct handles without
  link hijacking
status: Done
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-22T22:52:50Z'
labels:
  - security
  - business
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0402-hive-organisations.md
  - docs/adr/0301-outbox-transactionnel-rustycog.md
priority: high
ordinal: 77000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization administrator or invited collaborator, I want organization invitations bound to a verified email address or an explicit `@handle` target so that leaked or forwarded invitation links cannot admit an unauthorized account, while keeping multi-account and existing-member onboarding effortless.

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Related: [STORY-005](story-005%20-%20Add-an-external-provider-as-a-sign-in-method.md), [STORY-008](story-008%20-%20Verify-an-email-address-from-the-account-profile.md), [STORY-024](story-024%20-%20Configure-work-sign-in-for-my-organization.md)
- Technical work: [STORY-038.01](story-038.01%20-%20Hash-bearer-tokens-at-rest-and-deliver-verified-email-invitations-via-Telegraph.md), [STORY-038.02](story-038.02%20-%20Deliver-frictionless-handle-in-app-invitations-and-cross-account-email-linking-UX.md)

References: [ADR 0511 — Fortress Hardening](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) · [ADR 0402 — Hive Organizations](../../../../../../docs/adr/0402-hive-organisations.md) · [ADR 0301 — Transactional Outbox](../../../../../../docs/adr/0301-outbox-transactionnel-rustycog.md)

## Research, Security Rationale & UX/QoL Guardrails

- **Security gap closed:** Previously, `POST /organizations/{id}/invitations` returned the raw bearer token in JSON and persisted it in cleartext SQL, allowing anyone possessing a leaked link or database snapshot to join the organization under an unrelated email address.
- **QoL pitfall avoided (corporate vs. personal email mismatch & SMTP latency):** Collaborators are often signed into oodhive via a personal GitHub/email account (`handle@gmail.com`) when opening a work invitation sent to `name@company.com`, or face slow corporate SMTP quarantine delays. Returning a bare `403 Forbidden` creates severe onboarding friction.
- **Required UX design:**
  1. **Instant `@handle` in-app invite ([STORY-038.02](story-038.02%20-%20Deliver-frictionless-handle-in-app-invitations-and-cross-account-email-linking-UX.md)):** Invite existing platform users directly by handle with an instant in-app `Telegraph` notification (`0 s` SMTP wait) bound to their `(iss, sub)` principal.
  2. **Guided 1-click email linking on mismatch ([STORY-038.02](story-038.02%20-%20Deliver-frictionless-handle-in-app-invitations-and-cross-account-email-linking-UX.md)):** Offer a one-click *"Add and verify `<invited-email>` on my current account, or switch accounts"* continuation screen instead of a dead-end `403`.
- **Backend k6 E2E:** `required` (`E1-E4` depend on `Hive` outbox -> `Telegraph` delivery, `IAM` verified-email attestation across Envoy, and cross-account linking). User visual review of the Web invitation flows is mandatory before closing.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Creating an email invitation never exposes the raw invitation token in HTTP responses or read-only database queries; the invitee receives the single-use acceptance link exclusively through Telegraph delivery.
- [x] #2 E2 - An authenticated user whose account already owns the invited address as a verified email (or who was invited directly by @handle) can accept the invitation in one step and immediately receives the granted organization roles.
- [x] #3 E3 - An authenticated user signed in without verified ownership of the invited email cannot claim the invitation directly, and is instead offered a guided flow to add and verify that email on their current account or switch accounts before completing acceptance.
- [x] #4 E4 - Canceling, expiring, or consuming an invitation immediately prevents any subsequent acceptance attempt, and organization directory admission policies remain enforced.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Completed via STORY-038.01 and STORY-038.02 (PR #178).
<!-- SECTION:FINAL_SUMMARY:END -->
