---
id: STORY-006
title: Create an oodhive account with an external provider
status: Done
assignee: []
created_date: '2026-11-21T18:12:26Z'
updated_date: '2026-12-08T18:41:27Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/97
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228
documentation:
  - docs/functional/identite.md
  - docs/contracts/web-signup-account.md
ordinal: 6000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A person who wants a new oodhive account can create it using a compatible external identity provider as their initial sign-in method. This covers OpenID Connect and OAuth 2.0 services that provide a verifiable user identity, not a fixed list of providers.

## Entry and scope

This is approved product intent v1. Show the shared choice to create an account or use an existing oodhive account once per signup attempt. An email match never establishes a link. The existing-account branch uses the explicit linking journey in STORY-005 rather than creating a second account.

The interface is part of the story. Successful signup opens the first session only after the person has authenticated at the provider and finished signup. The destination after signup and interface copy are not fixed. Later sign-in, verifying a saved email from the profile, and changing email/password rules are outside this story. No delivery tasks are scheduled.

See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md) for existing API behavior, not additional acceptance criteria.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - A person chooses to create an account and authenticates with an unlinked provider that supplies an available email. When they confirm their username and finish signup, exactly one account is created with the linked provider and that primary address. The first oodhive session opens without another provider sign-in or separate oodhive email verification.
- [x] #2 E2 - Choosing I already have an oodhive account does not create a new account. The person can sign in with an established method and any required second factor, then separately confirm linking the provider.
- [x] #3 E3 - If the provider supplies an already registered email, show existing-account guidance on screen without sending a resumption email. The address match creates no account, draft, or link.
- [x] #4 E4 - If the provider identity is already linked, offer sign-in with the existing provider instead of creating a second account.
- [x] #5 E5 - If the person abandons before completing signup, no oodhive session is granted and no account is left able to sign in or use product features.
- [x] #6 E6 - If the provider supplies no email, the person enters an available address to finish signup. Save it as the unverified primary address; provider sign-in does not require confirming that address first.
- [x] #7 E7 - Mark a supplied primary address verified only if the provider confirms verification of that exact address. Otherwise it remains unverified.
- [x] #8 E8 - If the provider supplies a login, prefill the oodhive username with it as an editable suggestion. Otherwise the field is blank and the person fills it before completing signup.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #97 delivered and qualified GitHub as the first provider. Chromium fixtures and IAM integration cover both entry paths, account and identity conflicts without duplicates, no account or session before confirmation, supplied or manual email, the editable username suggestion, and the first bound session. Live GitHub signup was reported by the operator and corroborated by the stored account and method. The evidence covers GitHub; other provider configurations were not qualified in this delivery.
<!-- SECTION:NOTES:END -->
