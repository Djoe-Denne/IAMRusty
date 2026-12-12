---
id: STORY-007
title: Sign in with an already-linked external provider
status: Done
assignee: []
created_date: '2026-11-21T18:28:59Z'
updated_date: '2026-12-12T12:54:53Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/126
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48975364967
documentation:
  - docs/functional/identite.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
  - docs/contracts/iam-browser-session.md
ordinal: 7000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A returning person can sign in to their existing oodhive account with an external provider identity already linked to it. This covers compatible OpenID Connect providers and OAuth 2.0 services that provide a verifiable user identity.

## Identity and security

This is approved product intent v1. Sign-in uses the linked provider identity, never an email match. An unlinked identity does not create an account or establish a link during this sign-in journey. Provider linking and signup are separate in STORY-005 and STORY-006.

Complete all required authentication before opening an oodhive session. The [OWASP ASVS guidance on identity providers](https://github.com/OWASP/ASVS/blob/v5.0.0/5.0/en/0x15-V6-Authentication.md#v68-authentication-with-an-identity-provider) informs how to assess provider evidence; accepted evidence and freshness rules are not specified here. Return navigation does not grant access to a page the person is not allowed to see.

## Delivery scope

The interface is part of the story, but no delivery is scheduled. Provider outage recovery and unavailable return destinations are not defined here. See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md) for existing API behavior, not additional acceptance criteria.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - After successful provider authentication and completion of any required oodhive checks, open a session for the account attached to the authenticated provider identity, not an account selected by email.
- [x] #2 E2 - If the provider returns a different email or omits it, the authenticated, already-linked identity still signs in to the same oodhive account. Do not retarget the link or change any saved addresses.
- [x] #3 E3 - If the person cancels or the provider cannot authenticate them, no oodhive session opens and no account or link changes.
- [x] #4 E4 - After sign-in is complete, including any required second factor, return to the originating oodhive page or to the home page if sign-in was opened directly.
- [ ] #5 E5 - If oodhive can verify that an accepted provider used sufficient multi-factor authentication for this sign-in, do not request another code.
- [x] #6 E6 - If oodhive 2FA is enabled and adequate provider MFA cannot be verified for this sign-in, request the oodhive code and open no session unless it is valid. If oodhive 2FA is off, this fallback does not ask for a code.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Wave evidence for E1–E6 and G1–G3: native IAM tests cover project return and GitHub connector-fixture outcomes. Interactive linked GitHub sign-in on the deployed browser path remains open; GitHub OAuth profile data does not attest MFA.

Owner-confirmed manual qualification on the actual local HTTPS lab: after explicit Link, the linked GitHub login returned to the originating status page and opened the same oodhive account. The recorded instructions treated the direct-entry repeat as optional; direct entry, a differing or absent GitHub email, cancellation, and factor branches are not inferred from that report. Existing native provider-identity fixture evidence remains separately recorded.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Done on merge for the supported GitHub OAuth v1 scope. The linked report reconciles E1–E4 and E6 across IAM, rendered Web and the deployed browser path. The earlier real GitHub observation establishes the nominal owner journey; provider variants use controlled fixtures. E5 is conditional and not applicable to GitHub OAuth v1: the accepted current-sign-in MFA evidence set is empty. Its checkbox intentionally remains clear, not a positive MFA result. Revisit E5 with a positive case before accepting such evidence from any provider.
<!-- SECTION:FINAL_SUMMARY:END -->
