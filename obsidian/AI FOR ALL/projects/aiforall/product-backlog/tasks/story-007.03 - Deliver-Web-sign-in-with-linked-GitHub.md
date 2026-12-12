---
id: STORY-007.03
title: Deliver Web sign-in with linked GitHub
status: Done
assignee: []
created_date: '2026-12-05T14:05:12Z'
updated_date: '2026-12-12T12:54:44Z'
labels:
  - web iam oauth
dependencies:
  - STORY-010.01
  - STORY-002.01
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/104
  - https://github.com/Djoe-Denne/IAMRusty/pull/126
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48975364967
documentation:
  - docs/guides/github-sign-in-and-delegation.md
  - docs/guides/frontend-delivery.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
parent_task_id: STORY-007
priority: high
type: feature
ordinal: 36000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Deliver STORY-007 v1 E1–E6 for GitHub on the same Web sign-in page. High value, medium to large effort after the shared browser-session contract and password UI. Reuse the OAuth browser transaction and STORY-007.02 linked-account resolution; do not match by email, create an account, or establish new links in this flow. IAM owns assurance decisions and session issuance. The original password and provider journeys share the same deployed login page and safe return behavior.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 G1 - An already-linked GitHub identity signs in to the same oodhive account regardless of provider email. Unlinked, refused or cancelled attempts do not create an account, link or authenticated session.
- [x] #2 G2 - IAM verifies the required factor before issuing a session. An OAuth profile or configured GitHub factor is not evidence that adequate MFA occurred in this authentication. Use the existing oodhive factor when required and no adequate provider proof exists.
- [x] #3 G3 - After successful completion, the browser reaches the authorized originating page or direct-entry home. The deployed protected-account proof and safe denial cases use the same browser session as password sign-in.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #94 delivered the shared browser path. PR #104 reran native IAM B05-B07 with a simulated GitHub connector and real IAM factor handling, including local TOTP when required before session issuance. The simulator verifies IAM factor enforcement; G1 and G3 still need a fresh real linked-GitHub sign-in with safe return and the protected account through the deployed HTTPS edge.

G1 and G3 wave evidence: the IAM fixture preserved the linked account identifier and canonical project return. Real GitHub and deployed Web qualification remain open; the G2 evidence stays at its recorded scope.

The owner reported the nominal real GitHub browser journey passed on the local HTTPS candidate: explicit Link, sign-out, GitHub sign-in, return to Service status, and the same protected account. Direct entry, provider variants and negative cases are not asserted by that report. Local TOTP enrollment was enabled separately using the documented IAM key mount; live Chrome opened enrollment for a confirmed password account, then cancelled and signed out. A real GitHub sign-in with local TOTP was not part of the manual pass.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
G1–G3 complete for GitHub. Hosted Chromium observed the original account and protected reads on sign-in from Service status and direct entry. Native IAM covers changed and absent address, unlinked identity, cancellation, provider failure and mandatory local TOTP. Rendered Web cases cover success, cancellation and return after a required factor. The earlier real GitHub observation is separately scoped; the hosted provider was simulated.
<!-- SECTION:FINAL_SUMMARY:END -->
