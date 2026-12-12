---
id: STORY-005
title: Add an external provider as a sign-in method
status: Done
assignee: []
created_date: '2026-11-21T17:47:31Z'
updated_date: '2026-12-12T12:54:35Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/97
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228
  - https://github.com/Djoe-Denne/IAMRusty/pull/126
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48975364967
documentation:
  - docs/functional/identite.md
  - docs/contracts/web-signup-account.md
  - docs/missions/20261210-account-stories-delivery.md
  - docs/missions/20261212-browser-sign-in.md
ordinal: 5000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A signed-in account holder can link their account at an external provider as another way to sign in to the same oodhive account, without replacing existing sign-in methods.

## Provider scope

This story is not limited to specific providers. It covers any compatible OpenID Connect (OIDC) provider or OAuth 2.0 service from which oodhive can verify a stable user identity scoped to that provider. OAuth 2.0 authorization alone is not proof of identity. Configuring and accepting providers is separate from a person linking their account at a provider.

## Security and scope

This is approved product intent. Require recent oodhive authentication and explicit confirmation with the provider. A matching email address, even when verified, does not authorize linking or access to an existing account. Explain refusal reasons only after authentication on both sides, without identifying another account. The approved maximum is ten minutes from successful authentication through an established oodhive method, including any required second factor. Session renewal does not reset that age. Exact messages remain open.

The shared signup entry is shown once per attempt. The existing-account choice leads to this journey instead of creating an account. If an unlinked provider returns an already registered email, the entry journey guides the person on screen to sign in to the existing account. It creates no account or draft and sends no resumption email. This story does not define the full signup or provider sign-in journeys.

The interface is part of the intended journey. No delivery is scheduled. Account creation, signing in with an already-linked provider, replacing or removing a method, verifying an address from the profile, and merging oodhive accounts are separate. Linking does not grant access to provider resources or private projects.

See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md) for existing API behavior, not additional acceptance criteria.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - With recent oodhive authentication, the person can choose and confirm an available external provider identity without another oodhive sign-in prompt. The new method appears on the same account without replacing or removing existing sign-in methods.
- [x] #2 E2 - If the person cancels or provider authentication fails, no new sign-in method is added and existing methods are unchanged.
- [x] #3 E3 - Different email addresses do not prevent explicit linking. An importable provider address is saved as a secondary address without changing the primary address.
- [x] #4 E4 - If the provider email belongs to a different oodhive account, refuse the entire link, explain that the address cannot be used without identifying the other account, and leave the addresses and sign-in methods of both accounts unchanged.
- [x] #5 E5 - If the provider identity is already linked to another oodhive account, refuse and say the provider account is already linked without identifying the other account or transferring any sign-in method.
- [x] #6 E6 - Mark an imported secondary address verified in oodhive if the provider confirms verification of that exact address. Otherwise it remains unverified.
- [x] #7 E7 - If oodhive authentication is not recent, request authentication again through an established method with any required second factor. Do not add the link until that succeeds and the person confirms the provider link.
- [x] #8 E8 - When the person enters through I already have an oodhive account, the existing oodhive account must already have a verified email address before association. If it does not, do not add the link or create a new account.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #97 delivered explicit GitHub linking in Account Settings. Browser and IAM integration evidence covers confirmation, cancellation, secondary email import, both conflict types, and the guided verified-address requirement. A live Kind run persisted the GitHub association. E7 remains open for the product decision on the reauthentication window; the stale-session refusal was tested with an explicit policy, and the Kind value is specific to that lab.

Wave evidence for E7: the approved Link maximum is ten minutes. Native tests cover the configuration limit and stale confirmation after a successful ordinary renewal. The deployed reauthentication and fresh Link continuation remain open.

Owner-confirmed manual qualification on the actual local HTTPS lab: the nominal GitHub Link journey worked end to end, including explicit confirmation and the new GitHub sign-in method on the same account. Independently, live Chrome observed trusted renewal HTTP 204 followed by stale Link START HTTP 409 and the established-method reauthentication action. The nominal report does not establish a fresh confirmation specifically after the stale attempt, cancellation, provider collisions, or any required second-factor branch.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
E7 is complete for the supported GitHub Link flow. The hosted case observed a successful renewal, stale Link refusal with the owner still unlinked, then fresh sign-in to that same account, preview and explicit confirmation. The rendered settings fixture additionally requires a second factor before the retry. The hosted 30-second test window exercises the same rule as the ten-minute product ceiling; see the linked proof and previous live observation. All eight examples are resolved.
<!-- SECTION:FINAL_SUMMARY:END -->
