---
id: STORY-003
title: Recover account access by resetting the password
status: Done
assignee: []
created_date: '2026-11-21T16:33:04Z'
updated_date: '2026-12-12T11:05:15Z'
labels: []
dependencies: []
references:
  - https://github.com/Djoe-Denne/IAMRusty/pull/63
  - https://github.com/Djoe-Denne/IAMRusty/pull/104
  - https://github.com/Djoe-Denne/IAMRusty/pull/125
documentation:
  - docs/functional/identite.md
  - services/IAMRusty/qa/scenarii/16_password_reset_unauthenticated_success.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/references/session-iam-recovery-delivery-20261129.md
  - docs/adr/0320-password-sign-in-disablement.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/adr/0418-retire-platform-user-bearer-authentication.md
  - docs/contracts/platform-user-auth-retirement.md
  - docs/missions/20261212-story-003-recovery.md
  - services/IAMRusty/qa/scenarii/17_password_reset_authenticated_success.md
ordinal: 3000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Goal

A person who has forgotten the password for an existing email/password account and still has access to its inbox can set a new password and regain access. A signed-in person who knows their current password can change it directly instead.

## Delivery scope

After a successful reset from a link, keep the confirmation response and separate sign-in. Earlier browser sessions cannot renew from the reset commit and cannot grant new protected access on any supported browser path at or after five seconds from that commit, including during replication failure. If admission cannot verify a sufficiently fresh decision, it fails temporarily. The signed-in current-password flow and its existing reauthentication policy are unchanged.

The Web interface was deferred from the backend delivery and is included in [PR #104](https://github.com/Djoe-Denne/IAMRusty/pull/104). The backend work for E3 is tracked under STORY-003.03; the one-minute reset email limit remains separate under STORY-003.01.

See the [identity handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md) for the existing API behavior. The referenced QA scenario is an evidence candidate, not an additional product rule.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Anonymous requests for known and unknown addresses receive the same acknowledgement without disclosing account existence or revoking sessions or locking the account. Once the relay confirms a reset email, no new reset email is submitted for the same normalized address for 60 seconds across all sources. An event with an unknown outcome is never replayed; a fresh request may send after a fixed two-minute pause. Requests during that pause do not start another issuance cooldown. A late acceptance of the original ambiguous send can exceptionally put two relay acceptances less than one minute apart.
- [x] #2 E2 - Given a valid reset link, successfully saving a new password confirms the reset without creating a session. The interface invites the person to sign in separately with the new password.
- [x] #3 E3 - From the reset commit, earlier browser sessions, including on other devices, cannot renew. At or after five seconds from that commit, those sessions cannot obtain new protected access on any supported browser path, including during replication failure. If admission cannot verify a sufficiently fresh decision, it fails temporarily. This does not wait for session expiry or another sign-in.
- [x] #4 E4 - An expired or already used link cannot reset the password. The interface offers a new reset request on that page without requiring sign-in.
- [x] #5 E5 - A signed-in person who knows their current password can enter it with a valid new password and change it directly. oodhive confirms the change without sending a reset email or opening a new session. An incorrect current password leaves the password unchanged.
- [x] #6 E6 - If consecutive failures disabled password sign-in, verified recovery binds a new password and restores that method without signing the person in. Waiting alone does not restore password sign-in.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
E1 was amended on 2026-11-28 to allow bounded recovery from an unknown SMTP result. The other v4 examples remain unchanged.

Backend follow-up: STORY-003.01 and STORY-003.03 are Done in their respective scopes. Aggregate fallback saturation and independent IAM capacity reservation remain rollout requirements. See the linked session evidence.

E6 is delivered by PR #68. IAM disables password sign-in after ten consecutive definitive mismatches per account, across verified email aliases. Native IAM/PostgreSQL tests verified durable refusal, successful-login counter reset, verified recovery without session issuance, and rejection of stale password-registration continuations. See the PR and ADR 0320 for evidence and scope. The parent remains open for its other unqualified criteria.

PR #104 delivered the previously deferred Web interface. Local k6 (15 checks) and live Chromium verified real HTTPS Envoy, Telegraph delivery to MailHog, reset confirmation, separate sign-in, and recovery from a consumed link. Chromium fixtures also verify the expired-link path. E3 stays open: the historical hosted preview and native IAM witnesses do not qualify the five-second guarantee across every supported path. E5 stays open: the Web proof-bound change has fixture coverage, but the live signed-in change has not been qualified.

The public platform-user access model is browser-only on desktop and mobile (ADR 0417). The previous platform access JWT results remain historical evidence. E3 stays open until browser-session admission is qualified through the supported edge under controlled replication failure.

The earlier STORY-003.03 closure records access-JWT evidence. It does not qualify browser admission. The browser retirement contract requires immediate renewal refusal and a separate protected-access refusal after the five-second bound, with independent witnesses for a stalled subscriber, no upstream forwarding, and recovery of the admission path.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Done at merge of [PR #125](https://github.com/Djoe-Denne/IAMRusty/pull/125) for the supported browser product. The earlier open-item notes above describe the evidence available before this delivery. See the [proof and evidence](../../../../../../docs/missions/20261212-story-003-recovery.md).

E3: recovery and renewal serialize on the same account. The checkpoint argument bounds an old admission even if replication stalls. The two-device cutoff and writer outage are observed through the HTTPS gateway; the separate logout case exercises shared four-service admission. Capacity under aggregate load remains a rollout check.

E5: the signed-in journey covers rejection, retry, confirmation, continued use of the same session and separate sign-in with the replacement. IAM/PostgreSQL checks session count and the absence of a reset email event. Chromium verifies the rendered form with controlled HTTP responses; the hosted binding case exercises the deployed API.

The [deployed PR qualification](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48965170885) passed 179/179 checks at preview 44d04afc, including 12 recovery and 19 password-binding checks. The PR records the final revision gate.
<!-- SECTION:FINAL_SUMMARY:END -->
