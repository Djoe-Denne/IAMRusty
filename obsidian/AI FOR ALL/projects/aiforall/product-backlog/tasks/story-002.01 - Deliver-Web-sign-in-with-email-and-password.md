---
id: STORY-002.01
title: Deliver Web sign-in with email and password
status: Done
assignee: []
created_date: '2026-12-05T14:04:48Z'
updated_date: '2026-12-12T11:51:24Z'
labels:
  - web iam
dependencies:
  - STORY-010.01
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/104
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48968181490
documentation:
  - docs/guides/frontend-delivery.md
  - docs/contracts/iam-password-totp.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
parent_task_id: STORY-002
priority: high
type: feature
ordinal: 35000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Deliver STORY-002 v1 E1–E3 and the existing password TOTP requirement (STORY-004 E3) in the shared Web sign-in page. High value, medium effort after the browser-session contract. Reuse IAM password/TOTP authentication, the Web component reference, and the existing test fixtures. Change only the browser-facing authentication boundary and exact shell/edge paths needed for the journey; preserve the existing JSON clients. The shared session is owned and verified by IAM.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 W1 - A returning person can sign in from the public Web application or directly at /login; success returns to the authorized internal origin or, for a direct visit, the home page.
- [x] #2 W2 - Unknown email and wrong password have the same visible rejection. IAM issues no authenticated browser session for an invalid credential or an incomplete, invalid, or reused required second factor.
- [x] #3 W3 - The authenticated browser can read its own protected IAM account representation through the supported edge. Missing binding, expiration, and applicable revocation prevent access. Browser UI tests cover keyboard, focus, and reflow independently of the real IAM proof.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #94 delivered the shared binding; PR #104 reconfirmed direct Web password sign-in on the local HTTPS Envoy edge, separate sign-in after recovery, and a protected read for the same account. Browser fixtures cover safe return navigation; native IAM B03/B04 and browser fixtures verify the generic credential rejection and required-factor refusal. W3 stays open for deployed denial evidence covering missing binding, expiration, and revocation; the successful account read alone does not close it.

W3 wave evidence: native TLS and Postgres checks passed for the bound account read, missing proof, idle expiry, and logout/recovery outcomes. Deployed expiry and revocation remain open.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
W3 completes the existing W1 and W2 evidence. The deployed binding, logout and recovery checks cover successful reads and required refusals. The live inactive browser and the PostgreSQL idle test establish expiration independently of revocation. Chromium covers keyboard, focus and narrow layout.
<!-- SECTION:FINAL_SUMMARY:END -->
