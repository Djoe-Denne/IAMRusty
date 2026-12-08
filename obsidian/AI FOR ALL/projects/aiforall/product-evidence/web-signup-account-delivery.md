---
title: Web signup and account settings delivery
category: references
tags: [iam, testing, ci]
sources:
  - docs/contracts/web-signup-account.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/97
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228
  - https://github.com/Djoe-Denne/IAMRusty/commit/6bf2800fa135c5019d04a84d1a45d081300dada6
summary: PR #97 delivered email and GitHub signup, GitHub linking, and profile settings. This note links the canonical stories, qualification evidence, and two open criteria.
provenance:
  extracted: 0.95
  inferred: 0.05
  ambiguous: 0.0
created: 2026-12-08
updated: 2026-12-08
---

# Web signup and account settings delivery

[PR #97](https://github.com/Djoe-Denne/IAMRusty/pull/97) merged at
`3e0405de`. It connects email and GitHub signup to the account settings
surface. For the approved outcomes and current status, use
[[projects/aiforall/product-stories|Product stories]]. This is a delivery
snapshot; it does not revise the stories or approve the proposed contract.

## What shipped

- **Email signup:** people choose a username before email verification is
  requested. Neither completing the username step nor verifying the address
  creates a session. The verification screen offers separate sign-in;
  an expired link offers anonymous resend.
- **GitHub signup:** confirmation creates the account, its first sign-in
  method and its first browser session together. An address match offers
  existing-account guidance and creates no association. If GitHub supplies
  no email address, the person can enter one; it starts unverified.
- **GitHub linking:** account settings shows a preview, with a separate
  confirmation to add the method. Linking preserves the primary address
  and existing sign-in methods. When entering through the existing-account
  choice, an already verified oodhive address is required before importing
  the provider address.
- **Account settings:** saved username and avatar can be updated; email is
  read-only. Cancel discards pending changes. The linked status reflects
  the saved GitHub method, including one created at signup.

See the [Web signup and account contract at the merge](https://github.com/Djoe-Denne/IAMRusty/blob/3e0405de961612a5dfb569068be37a9ea6bb73b0/docs/contracts/web-signup-account.md)
and the [[projects/aiforall/references/session-iam-recovery-delivery-20261129|earlier IAM delivery]]
for the backend profile, conflict handling and address verification work.

## Qualification and open criteria

The [hosted CI run for `5a142819`](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48125431228)
passed the required check, SonarCloud, the IAM test partitions, and Web
build and Envoy smoke. The hosted OAuth browser end-to-end job was skipped.
The [Backlog update at `6bf2800f`](https://github.com/Djoe-Denne/IAMRusty/commit/6bf2800fa135c5019d04a84d1a45d081300dada6)
records local integration and browser fixture evidence separately from
Kind observations. The provider evidence is specific to GitHub.

- [[story-006 - Create-an-oodhive-account-with-an-external-provider|STORY-006]]
  and [[story-012 - View-and-update-my-account-profile|STORY-012]] were marked
  **Done** for the qualified delivery.
- [[story-001 - Email-signup|STORY-001]] E1 remains open: anonymous Web
  reading of an active public project was outside this delivery.
- [[story-005 - Add-an-external-provider-as-a-sign-in-method|STORY-005]] E7
  remains open: stale authentication was exercised under an explicit test
  policy; the product reauthentication duration is still undecided.

For [[projects/aiforall/aiforall|oodhive]] delivery reviews, record what the
browser fixture, service integration, and live edge each demonstrate. A
passing CI check alone cannot substitute for a skipped provider journey. ^[inferred]
