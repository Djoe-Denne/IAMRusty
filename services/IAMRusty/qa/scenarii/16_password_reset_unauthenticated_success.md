# Password Reset (Unauthenticated) - Success

## What we want to test
Complete password reset flow for users who forgot their password.

## Why
Verify users can recover access via email-based password reset.

## How
1. POST `/api/auth/password/reset-request` with email → generic success
2. POST `/api/auth/password/reset-validate` with token → verify validity
3. POST `/api/auth/password/reset-confirm` with token and new password.
4. Sign in separately with the new password and verify success.

## Expectation
- 200 generic message on request (anti-enumeration)
- 200 with masked email on validation
- Confirmation returns `200` with no access token, refresh token or session cookie.
- Earlier browser sessions cannot renew once the reset commits. They cannot
  obtain new protected access at or after commit plus five seconds, including
  with replication stalled. Validate this separately through the supported
  browser edge.
