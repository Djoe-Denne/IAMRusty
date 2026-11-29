# Password Change While Signed In

## What we want to test
A signed-in user can change their password directly by providing the current
password and a valid replacement. An incorrect current password leaves the
original credential unchanged.

## Why
Verify users can securely change passwords while logged in.

## Correct current password

1. In the IAM HTTP/PostgreSQL test fixture, sign in to a fresh password
   account and retain its access and refresh tokens. Confirm the account has
   a persisted `refresh_tokens` row and no reset email intent.
2. POST `/api/auth/password/reset-authenticated` with the existing bearer,
   correct `current_password`, and valid `new_password`.
3. Expect `200` with exactly
   `{"message":"Password has been successfully changed"}` and no `Set-Cookie`
   header. Before any further sign-in or refresh, confirm there are zero
   `refresh_tokens` rows for the account and zero `rustycog_outbox_events` rows
   with `event_type = 'password_reset_requested'` and `aggregate_id` equal to
   that account's ID. The latter checks that IAM did not initiate a reset email.
4. Verify that the original access token still works on `GET /api/me`, the
   old refresh token returns `401` on `POST /api/token/refresh`, and the
   authentication epoch remains unchanged.
5. Explicitly sign in with the old password and expect `401`. Sign in with the
   new password and expect `200`.

## Incorrect current password

1. Sign in to a separate password account and use its bearer to call the
   same change endpoint with an incorrect `current_password` and a valid,
   distinct proposed password.
2. Expect `400` with error code `incorrect_current_password`.
3. Explicitly sign in with the proposed password and expect `401`. Sign in
   with the original password and expect `200`.
