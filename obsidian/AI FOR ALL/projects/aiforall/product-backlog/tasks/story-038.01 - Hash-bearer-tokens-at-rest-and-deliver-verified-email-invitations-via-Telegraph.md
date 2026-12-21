---
id: STORY-038.01
title: >-
  Hash bearer tokens at rest and deliver verified-email invitations via
  Telegraph
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-21T22:04:51Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0402-hive-organisations.md
  - docs/adr/0301-outbox-transactionnel-rustycog.md
parent_task_id: STORY-038
priority: high
type: task
ordinal: 80000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Eliminate cleartext bearer/one-time tokens at rest across `Hive` and `IAMRusty`, remove raw invitation tokens from `Hive` HTTP creation responses, deliver single-use invitation links through transactional outbox -> `Telegraph`, and enforce cryptographic `IAM` verified-email attestation on invitation acceptance.

**Covers:** [STORY-038](story-038%20-%20Invite-collaborators-safely-through-verified-email-or-direct-handles-without-link-hijacking.md), E1, E2, E4 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillars 4a & 5b). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** M (`~1.5 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Complements: [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md)

## Verified Code Starting Points & Design Advice

1. **One-way token digest storage (`~1 µs` CPU, `0` network hops):**
   - Replace cleartext `organization_invitations.token` storage in `services/Hive/infra/` and `services/Hive/application/src/usecase/invitation.rs` (plus password recovery and email verification token tables in `services/IAMRusty/infra/`) with a 256-bit CSPRNG raw token generated solely in transient memory and persisted only as a one-way digest (`SHA-256` or keyed `HMAC-SHA-512` verifier aligned with `STORY-022`).
   - Add a deterministic migration dropping or invalidating unhashed legacy rows (no production compatibility backfill needed per `AGENTS.md`).
2. **Outbox-driven `Telegraph` delivery & HTTP DTO hardening:**
   - Remove `token` from `Hive` `InvitationResponse` on `POST /organizations/{id}/invitations` (amending [ADR 0402](../../../../../../docs/adr/0402-hive-organisations.md) via contract update and syncing `contracts/web-backend-contract.json` under [ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)).
   - Emit an atomic transactional outbox event ([ADR 0301](../../../../../../docs/adr/0301-outbox-transactionnel-rustycog.md)) consumed by `Telegraph` ([ADR 0313](../../../../../../docs/adr/0313-telegraph-notification-outbox-atomique.md)) to dispatch the invitation email; keep raw token values excluded from general event replay logs or encrypt the outbound delivery envelope with short TTL.
3. **Verified-email / target-principal check on `accept_invitation`:**
   - In `InvitationUseCaseImpl::accept_invitation` (`services/Hive/application/src/usecase/invitation.rs`), perform the outbound `IAM` verified-email attestation check in **Phase 1 (outside `DatabaseTransaction`)** alongside `directory.admitted`, preserving PR #160's lock-free external I/O invariant before acquiring `organizations` `FOR SHARE` and `organization_invitations` `FOR UPDATE` in Phase 2.
   - Return a structured domain error (`EmailMismatchRequiresLinking { invited_email_hint }` -> HTTP `409`/`403` machine code) so `Web` can trigger the guided 1-click email-linking UX rather than a generic failure.
4. **Verification & Backend k6 E2E:** `Backend k6 E2E: required` (`E1`, `E2`, `E4` traverse `Hive` -> SQS/outbox -> `Telegraph` -> MailHog/SMTP and `Hive` -> `IAM` internal attestation through Envoy).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Hive organization_invitations and IAM recovery/verification tables store only cryptographic digests at rest; POST /organizations/{id}/invitations omits the raw token and publishes delivery atomically to Telegraph.
- [x] #2 E2 - InvitationUseCaseImpl::accept_invitation verifies IAM email ownership (or target principal match) outside the SQL write transaction and rejects unverified or mismatched principals fail-closed with a structured machine error code.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
E1 and E2 verified and merged on master via PR #170 (16ce02aa, CI 54/54 PASS, SonarCloud 93.6% new coverage / 0 code smells) and PR #173 (5ae9c39f, CI 50893846610 54/54 PASS, hosted /k6-e2e run 50897208958 6/6 Kind shards PASS + unified Allure PASS + verify-current PASS with live MailHog sidecar, sealed X25519 delivery envelopes, IAM_DELIVERY_PUBLIC_KEY, HIVE_DELIVERY_PUBLIC_KEY, hive-address mTLS verified-address check, and auth-invitation-create/accept).
<!-- SECTION:NOTES:END -->
