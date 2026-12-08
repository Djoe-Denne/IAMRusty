# Web password recovery

Status: **Proposed**. Scope: STORY-003 E2–E5, alongside the
[IAM browser session](iam-browser-session.md) and
[password recovery liveness](password-recovery-session-liveness.md) contracts.

## Anonymous recovery

The sign-in form links to `/reset-password`. Opening that page directly lets
people request an email without a session. An email link opens the same
page with a single `token` field in the URL fragment. The fragment is
removed from the address bar and retained only in page memory. A reset link grants only the
ability to reset a password. It cannot grant an authenticated session,
satisfy a second factor, or change the account's factor configuration.

- `POST /iam/api/auth/password/reset-request` takes `{email}` and displays
  the same acknowledgement for every admitted request.
- `POST /iam/api/auth/password/reset-validate` takes `{token}` and displays
  the password form for a valid link. A malformed, expired or previously
  used link offers a fresh anonymous request.
- `POST /iam/api/auth/password/reset-confirm` takes `{token,new_password}`.
  Success is confirmed only on an IAM success response. The page then
  offers a separate visit to `/login`. A link that expires or is consumed
  after form display is handled the same as a refused validation.

These requests are same-origin HTTPS, omit browser credentials and use
`no-store` and `no-referrer`. The exact Web shell route sends `Cache-Control:
no-store` and `Referrer-Policy: no-referrer`. Do not include link tokens in
browser storage, navigation destinations or diagnostics. Show only static
public feedback for failure; do not display upstream error details.

Telegraph sends the same HTTPS fragment link in the text and HTML email.
The deployment may set `TELEGRAPH__TEMPLATE__RESET_PASSWORD_URL` to its
trusted HTTPS `/reset-password` URL. It defaults to
`https://www.oodhive.org/reset-password`. The configured destination cannot
contain credentials, a query, or a fragment.

The [existing reset transaction](password-recovery-session-liveness.md)
continues to own credential replacement and invalidation. Requesting or
validating a link does not end existing sessions. A successful reset
revokes earlier renewal and access according to that contract; Web
presentation and simulated email cannot qualify revocation timing.

## Signed-in password change

Account settings renders the password form only for a verified browser
account. `POST /iam/api/auth/password/reset-authenticated` accepts
`{current_password,new_password}`. It uses a fresh exact resource challenge
and proof from the displayed account's existing browser key. Do not send a
bearer credential or client-selected account ID. Incorrect current password
gets dedicated feedback without clearing the existing browser session.
Confirmation follows a successful IAM response; the operation sends no
reset email, creates no session, and does not change MFA enrollment.

## Sign-in regression qualification

STORY-002.01 and STORY-007.03 use the same existing sign-in form and browser
admission after recovery. Keep the approved return route, separate local
factor prompt when required, proof-bound account read, and logout tests
from the [IAM browser session contract](iam-browser-session.md#10-fixed-observable-qualification-cases).
The native `browser_session` target exercises the IAM password, simulated
GitHub connector, local factor, protected account, logout, and recovery
revocation cases. The Web fixture exercises visible feedback and navigation.
These results do not replace the same-origin HTTPS/Envoy or live GitHub
checks required for deployed qualification.
