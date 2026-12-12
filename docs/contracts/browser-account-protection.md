# Browser account protection

Implementation contract for STORY-008, STORY-009, STORY-013 and
STORY-014 in [PR #127](https://github.com/Djoe-Denne/IAMRusty/pull/127).
The [browser contract](iam-browser-session.md)
governs proof binding, replay, origin, cookies and the writer boundary.

## Addresses and the sign-in notice

The [saved address API](iam-profile-email-verification.md) uses the displayed
account's browser binding. The landing is `/account/settings#<opaque proof>`.
Opening it strips the fragment and offers an explicit confirmation; it never
confirms or sends mail. Normal sign-in can return to settings in the same tab.
Unusable proofs have one neutral response. Only the account holder can request
another email for an eligible saved address.

The owner selected the existing transition to disabled password sign-in
after ten consecutive definitive mismatches as the qualifying account event
on 2026-12-12. IAM records at most one pending notice per account. Resetting
a password alone neither produces nor consumes a notice. A successful sign-in
can atomically claim it if no local factor is enabled. Activation clears
outstanding recommendations. The sign-in response can carry
`recommend_totp: true`; the notice offers activation or dismissal without gating navigation.
No new failure threshold, security email or per-request alert is introduced.

Let `N(u)` be the number of unclaimed notices for account `u`. Initially
`N(u) = 0`. Its primary key and conflict-tolerant insert make every qualifying
transition map `N(u)` to `min(1, N(u) + 1)` when unprotected. Activation
maps it to zero. A completed eligible sign-in returns the notice exactly
when its conditional delete removes one row. The writer lock orders these
operations; even two simultaneous eligible completions cannot both remove
that row. A failed transaction restores it. A reset or account read does
not claim it. This proves at most one committed instruction per group, not
delivery of a response lost after commit.

## Changing authenticators

Initial activation returns a single-use recovery code in the successful
confirmation response. IAM stores only its digest, bound to that enrollment.
Authenticator codes and setup material stay out of logs, request URLs,
events and durable browser storage. The [saved-address delivery contract](iam-profile-email-verification.md)
allows the email link in the private mail outbox and mail transport. Web
keeps the fragment in memory, except for an explicit sign-in handoff in
same-tab session storage. Settings consumes that handoff on return and
discards the pending prompt on departure. Neither the provider nor a
server request URL receives the fragment.

- Planned replacement begins with a signed request from settings. The owner
  signs in again with an established method and the existing app. Provisioning
  requires the same account and a new session issued after the request with
  evidence of the current enrollment. Renewal does not refresh authentication.
- Lost-app recovery starts only within the still-pending second-factor step of
  regular sign-in. It requires the unused recovery code for the active factor.
  Recovery never exchanges a pending transaction for an ordinary session.
- A staged setup is bound to the authority that prepared it, the account epoch
  and the old enrollment. Cancellation, expiry or invalid input cannot replace
  the old app. Under the account lock, confirmation revalidates the authority
  and the first code from the new app. Only the successful transaction rotates
  the active factor and recovery digest, advances the account epoch, and
  records an email intent if an already verified destination exists. An
  interrupted preparation does not consume a recovery code. A new code is
  offered after every successful rotation.
- The reauthenticated session alone moves to the new epoch on planned
  replacement. Recovery moves no session. A successful response waits out
  the replica admission horizon, including clock uncertainty. Renewal is fenced at the
  writer commit; by the time success is reported, earlier sessions cannot
  start protected requests. Work already admitted can finish.

## Wire contract and invariants

The established `authenticator` challenge binds exactly to
`POST /iam/api/browser/authenticator`. `{action:"request"}` returns `201`
with `request_id`. After reauthentication, `{action:"begin",request_id}`
returns `201` with `enrollment_id` and `otpauth_uri`. Lost-app recovery
instead uses the existing pending `POST /iam/api/browser/mfa` proof and
`{action:"recover",recovery_code}`. The response has the same setup shape.
For both flows use the original operation with `{action:"cancel",enrollment_id}`
or `{action:"confirm",enrollment_id,code}`. Cancellation returns `200`
with `state:"cancelled"`. Confirmation returns `200` with `recovery_code`
and no session cookie. Do not retry an uncertain confirmation automatically.

The account lock orders concurrent sign-ins, rotations and password resets.
For a given old enrollment and epoch, the first committed rotation changes
both. Any later confirmation must either find the same staged row and old
authority or fail. The first transaction removed that row, so at most one
rotation and one notification intent can commit. Rollback restores the
row, old factor, old backup digest and original epoch. The notification
contains only event metadata, the account ID and a verified recipient.
The primary verified address is preferred, then the lowest saved ID; the
exact profile-verified address also qualifies. With no verified recipient,
the transaction emits no intent.

For commit time `T`, earlier session epochs cannot renew from `T`. Under
the [replica delivery envelope](../missions/20261212-story-003-recovery.md),
admission from a stale positive decision is strictly earlier than `T + 5 s`.
The replicated listener waits five seconds after the writer succeeds, so
no such admission can occur at or after the successful response. Only the
planned replacement's newly authenticated session is advanced in the
transaction. Recovery has no survivor.

See the OWASP guidance on [email ownership](https://cheatsheetseries.owasp.org/cheatsheets/Email_Validation_and_Verification_Cheat_Sheet.html#email-ownership-verification),
[unusual activity notifications](https://cheatsheetseries.owasp.org/cheatsheets/Credential_Stuffing_Prevention_Cheat_Sheet.html#notify-users-about-unusual-security-events)
and [changing authentication factors](https://cheatsheetseries.owasp.org/cheatsheets/Multifactor_Authentication_Cheat_Sheet.html#changing-mfa-factors).
