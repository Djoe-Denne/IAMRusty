---
id: STORY-010
title: Stay signed in while using oodhive
status: Done
assignee: []
created_date: '2026-11-21T19:21:41Z'
updated_date: '2026-12-12T11:51:40Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48968181490
documentation:
  - docs/functional/identite.md
  - docs/guides/repository-security.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
ordinal: 10000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A person already signed in to oodhive can continue using it or return in the same browser without signing in again while their session is still valid or can be renewed. Closing the browser is not signing out.

## Scope

This is approved product intent v1. The journey starts after successful sign-in. Signing out and recovering account access are separate journeys. Session lifetime, idle expiration, and what happens during a temporary connection failure are not specified here. The interface is part of the intended journey; no delivery is scheduled.

See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md#session) for existing session API behavior, not additional acceptance criteria.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - While the person is using oodhive, if their short-lived access expires but their session can still be renewed, they continue without a new sign-in prompt or an unexpected change of page.
- [x] #2 E2 - If the session has ended and cannot be renewed, require normal sign-in before further protected activity. Renewal cannot reopen a session ended by sign-out or password recovery.
- [x] #3 E3 - After the person closes the browser without signing out and returns in the same browser, resume their session without a sign-in prompt if it is still valid or renewable. Otherwise require sign-in before protected activity.
- [x] #4 E4 - A copy of the cookies or tokens from an oodhive session is not enough on its own to access the account or renew the session from another browser.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
STORY-010.01 tracks the browser-session security contract required before Web sign-in work on STORY-002 and STORY-007. The server owns session state and admission; the Web application consumes verified session state. E4 requires independently verified browser binding in addition to secure cookie attributes.

Wave evidence for E1–E4: native tests cover renewal, explicit idle aging, logout, and recovery revocation. The deployed browser lifecycle and same-profile restart remain open. See the delivery note for the access-expiry interpretation.

Owner-approved activity-driven E1 interpretation proved on real local HTTPS Chromium: trusted activity renewed with 204 and the same protected account returned 200 beyond the original 1800-second cutoff, with zero main-frame navigations. A real Chrome process close/relaunch in the same profile restored the same account while valid; re-opening an inactive profile after the original idle deadline required sign-in with a denied session challenge. Logout and confirmed password recovery also returned the old browser to sign-in. Hosted auth-browser-password-binding passed its 24-request HTTP controls for copied cookie and unrelated signer; the HTTP result is distinct from a separate browser-profile transfer test.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
E1 and E3 retain their live Chrome evidence. E2 and E4 are supported by the deployed binding, logout and recovery checks on the PR #125 merge tree, alongside the native expiration and revocation tests. A session reference by itself does not authorize either protected account access or renewal. No claim is made about transferring a complete browser profile.
<!-- SECTION:FINAL_SUMMARY:END -->
