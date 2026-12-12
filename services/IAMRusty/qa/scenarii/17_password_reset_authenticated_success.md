# Password Change While Signed In

## What we want to test
A signed-in user can change their password directly by providing the current
password and a valid replacement. An incorrect current password leaves the
original credential unchanged.

## Why
Verify users can securely change passwords while logged in.

## Browser journey

1. Sign in to a fresh password account. In account settings, submit an
   incorrect current password and a valid, distinct replacement.
2. Expect `400` with `incorrect_current_password`. The form identifies the
   current-password field and keeps the account signed in. The proposed
   password has not taken effect.
3. Retry with the original current password. Both attempts use the existing
   browser session and a fresh proof for
   `POST /iam/api/auth/password/reset-authenticated`.
4. Expect `200` with `{"message":"Password has been successfully changed"}`.
   Neither response sets a new cookie. Confirm that settings shows success
   and that the same session can read the same account.
5. Before another sign-in, verify the unchanged authentication epoch, one
   active session, no reset token and no `password_reset_requested` event
   for that account. A separate sign-in rejects the old password and accepts
   the replacement.

## Evidence

The [IAM PostgreSQL test](../../tests/browser_recovery_race.rs) observes
durable state and outbox effects. The [hosted binding case](../../../../ops/tests/k6/scenarios/auth/browser-password-binding.js)
uses the HTTPS gateway. The [Chromium fixture](../../../../web/e2e-login/browser-binding.spec.ts)
checks visible feedback and retry behavior with controlled HTTP responses.
