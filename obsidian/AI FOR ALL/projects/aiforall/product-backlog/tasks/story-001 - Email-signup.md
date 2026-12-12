---
id: STORY-001
title: Email signup
status: Done
assignee: []
created_date: '2026-11-21T14:58:04Z'
updated_date: '2026-12-12T11:51:17Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/97
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228
documentation:
  - docs/functional/identite.md
  - docs/functional/projet.md
  - docs/contracts/web-signup-account.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
ordinal: 1000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A person without an account can sign up with an email address and password, confirm the address, and then sign in separately. Reading an active public project does not require an account.

## Delivery scope

This is approved product intent v2 for the complete journey. Keep the existing backend behavior; no backend change is requested. The interface described in the examples is part of the story but deferred from delivery. A future delivery plan must scope backend and interface work separately; no delivery tasks are scheduled here.

General sign-in, account recovery, and adding a sign-in method are separate stories. Verification link lifetime and exact resend feedback are not specified here.

See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md) and [project visibility guide](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/projet.md) for the existing behavior.

## Authentication protections

The acceptance examples define the intended signup journey. Any difference in the backend is a gap, not a reason to change the agreed behavior. This story neither adds signup-specific abuse protections nor removes existing safeguards. Shared password policy still applies; changes to it are outside this story's delivery scope.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - A visitor can open and read an active public project without an account.
- [x] #2 E2 - After entering an email address and password, the person chooses a username. Completing that step triggers the verification email without signing them in. The deferred interface prompts them to check their inbox and offers resend immediately, without a sign-in attempt.
- [x] #3 E3 - A sign-in attempt before the username is chosen reports incomplete registration. After that step, IAM refuses password sign-in until the address is confirmed; neither case creates a session. For the unconfirmed-address result, the deferred interface shows the verification message and offers resend.
- [x] #4 E4 - A valid verification link confirms the address without opening a session or issuing a sign-in cookie. The deferred confirmation screen invites the person to sign in separately with their password.
- [x] #5 E5 - An expired link is refused without confirming the address. The existing resend operation can request a new email without sign-in; the deferred expired-link page offers that action directly.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #97 delivered E2-E5: email signup and username completion, pending sign-in refusals, verification with separate sign-in, and expired-link resend. Chromium and IAM integration covered the branches; the Kind smoke used a real Telegraph message captured by MailHog and a separate password sign-in. E1 remains open: anonymous reading of an active public project in the Web UI was outside this delivery.

Wave evidence for E1: the anonymous project page and exact shell route pass the Web fixture and native shell checks. The deployed positive project body and ineligible-project denial remain open.

2026-12-10 live qualification: real local HTTPS Chromium without an account rendered the independently published public-active Manifesto project title and description on direct navigation and reload (API 200, no credential headers). An independently created private project was readable by its owner and returned 403 anonymously, with a generic unavailable UI and no protected fixture content exposed. Only Taskboard catalogue metadata was synthetic; setup used the normal authenticated API and ACL convergence.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
All five examples are complete. PR #97 and the December 10 live Chrome report cover signup, confirmation, resend, separate sign-in and public project entry, with a private-project refusal control. The linked delivery record distinguishes real ingress and mail from the Web fixtures.
<!-- SECTION:FINAL_SUMMARY:END -->
