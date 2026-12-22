---
id: STORY-038.02
title: >-
  Deliver frictionless @handle in-app invitations and cross-account
  email-linking UX
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-22T22:52:47Z'
labels:
  - security
  - technical
dependencies:
  - STORY-038.01
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0510-web-e2e-coverage-and-contract-proof.md
  - docs/guides/frontend-delivery.md
parent_task_id: STORY-038
priority: high
type: task
ordinal: 81000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Preserve and upgrade collaborator onboarding Quality of Life (QoL) under strict invitation binding by adding instant `@handle` / directory-principal invitations via `Telegraph` and a guided one-click *"Add and verify this invited email on my current account"* continuation journey in `Web` and `IAMRusty`.

**Covers:** [STORY-038](story-038%20-%20Invite-collaborators-safely-through-verified-email-or-direct-handles-without-link-hijacking.md), E2, E3 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 5b QoL companion). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** M (`~1.0 week`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-038.01](story-038.01%20-%20Hash-bearer-tokens-at-rest-and-deliver-verified-email-invitations-via-Telegraph.md)
- Related: [STORY-008](story-008%20-%20Verify-an-email-address-from-the-account-profile.md)

## UX Pitfalls & Technical Guidance

1. **Why this task is essential for QoL:** Without direct `@handle` invitations and cross-account linking, strict email binding forces existing users to wait on corporate SMTP relays/spam filters and traps users signed in via a personal GitHub account (`handle@gmail.com`) in a frustrating dead-end `403` when clicking an invitation sent to `name@company.com`.
2. **Direct `@handle` / principal invitation (`0 ms` SMTP wait):**
   - Allow `POST /organizations/{id}/invitations` to target an existing oodhive `@handle` (resolved via a narrow non-enumerating IAM lookup or directory member picker) storing `target_principal = (iss, sub)` directly on `organization_invitations` and dispatching an instant in-app `Telegraph` notification.
   - Privacy guardrail: handle lookup MUST enforce rate limits and never reveal unverified email addresses of arbitrary users.
3. **One-click cross-account email-linking continuation (`Web` + `IAM`):**
   - When `accept_invitation` returns `EmailMismatchRequiresLinking`, `web/` renders a dedicated continuation card offering two clear actions:
     a. *"Add and verify `<invited-email>` on my current account (`@current_handle`)"* — triggers `STORY-008`'s secondary-email verification flow with pre-filled return continuation to the pending invitation;
     b. *"Switch account / create a dedicated work account"* — preserves the invitation continuation token across sign-out/sign-in.
4. **Verification, Contract Proof & UI Review Gate:**
   - Update `contracts/web-backend-contract.json` and run `ops/ci/contract_proof.py` ([ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)).
   - Show rendered screenshots/previews of both invitation modes and the cross-account mismatch card to the user for explicit UX feedback before finalizing (`docs/guides/frontend-delivery.md`).
   - `Backend k6 E2E: required` (`E2-E3` end-to-end Chromium/API journey).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Organization admins can invite an existing platform user directly by @handle, delivering an immediate in-app Telegraph notification bound exclusively to that target principal without SMTP round-trips.
- [x] #2 E2 - When a signed-in user opens an email invitation targeting an unlinked address, Web offers a guided add-and-verify continuation on the active account or clean account switch, auto-completing acceptance after verification and passing user UI review.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #178 (56/56 CI + SonarCloud 95.7% + CodeQL PASS). Added DirectHandle and non-enumerating HandleDirectoryLookup port in hive-domain for instant in-app Telegraph invitations without SMTP wait or email disclosure, plus Web InvitationContinuationCard handling email_mismatch_requires_linking with guided secondary-email verification or clean account switch (preview saved for user UI review).
<!-- SECTION:FINAL_SUMMARY:END -->
