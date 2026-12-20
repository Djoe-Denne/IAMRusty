# Email and password authentication

For account holders, see [change or reset an oodhive password](../../../docs/functional/identite.md#your-oodhive-password).
This page covers IAM integration. The [HTTP reference](API_REFERENCE.md)
lists the supported routes. Paths below include the `/iam` gateway prefix.

## Register and sign in

Use the [browser client](../../../web/src/features/sign-in/browserClient.ts)
over the configured HTTPS gateway. It manages browser keys, pending attempts,
challenges and fresh proofs. Keep credentials, cookies, verification links
and proof material out of application logs.

1. `POST /iam/api/browser/signup` starts a browser-bound email and password
   registration. On `202 username_required`, send the chosen username to
   `POST /iam/api/browser/signup/complete`. A `409 username_taken` allows
   a new choice with a fresh proof.
2. `202 verification_required` means the address still needs verification.
   The email link can open in another browser. Completing signup or verifying
   an address grants no session. See the [signup contract](../../../docs/contracts/web-signup-account.md#entry-and-email-signup).
3. Use a pending challenge for `POST /iam/api/browser/password`. When IAM
   returns `202 mfa_required`, complete the same attempt at
   `POST /iam/api/browser/mfa`. The password check alone cannot authorize
   an account read while a factor is pending.
4. An authenticated browser uses an opaque 32-byte session reference in an
   HttpOnly cookie and a fresh proof for each protected operation. Read the
   admitted account at `GET /iam/api/me`. See the [session contract](../../../docs/contracts/iam-browser-session.md)
   for challenge binding, renewal and termination.

Unknown accounts and wrong passwords share `401 invalid_credentials`. An
empty password or one exceeding 4,096 UTF-8 bytes gets the same generic
response after proof and rate admission, without a password mismatch debit.
An unavailable verifier or exhausted capacity yields `503 authentication_unavailable`.
Preserve the distinction when handling failures.

## Configure and rotate the verifier

Configure `[password_verifier]` explicitly in [IAM TOML](../config/example.toml).
The `standard` profile uses Argon2id v19 with 512 MiB per operation, three
passes, four lanes and a fresh 16-byte salt. IAM binds the transient
32-byte derivation to the writer's account UUID and versioned metadata.
An independent OpenBao Transit HMAC-SHA-512 authority verifies the tag.
Store the versioned record only. Never persist the password, raw derivation
or a standalone PHC string.

Use the [operator procedure](../../../docs/contracts/password-verifier.md#rotation-and-retirement)
for a version change. Keep `key_id` stable. Coordinate the deployment with
the provider's latest version. Only its immediate predecessor can be allowed
explicitly for up to 24 hours. Successful verification during the overlap
allows a conditional upgrade with a fresh salt. A concurrent reset, change
or disablement takes precedence over stale work. Accounts that miss the
overlap require recovery.

The [implementation](../infra/src/auth/password.rs) bounds admission without
a waiting queue. Two workers need 1 GiB for workspaces alone. A running
derivation retains its permit through cleanup, including after cancellation.
The [deployment guide](../../../docs/guides/enterprise-setup.md#operate-the-iam-password-authority)
distinguishes IAM key rotation from changing credentials or rotating an
organization's project key.

## Change or recover a password

- **Signed in:** `POST /iam/api/auth/password/reset-authenticated` uses the
  current session, fresh proof, `current_password` and `new_password`. The
  admitted principal identifies the account. A successful change preserves
  the session, epoch and factor enrollment. See the [browser scenario](../qa/scenarii/17_password_reset_authenticated_success.md).
- **Forgotten password:** use `reset-request`, `reset-validate` and
  `reset-confirm` under `/iam/api/auth/password/`. Keep the request response
  generic. Confirmation is sessionless. Earlier sessions cannot renew after
  commit and lose protected access within five seconds. Require a separate
  sign-in. See [recovery](../../../docs/contracts/web-password-recovery.md)
  and [session enforcement](../../../docs/contracts/platform-user-auth-retirement.md).
- **Company account:** use the employer's recovery service for a directory
  password. [Work sign-in and linking](../../../docs/functional/work-sign-in.md)
  remain separate from local password verification.

## Verification

The [verification targets](../../../docs/contracts/password-verifier.md#verification)
cover the independent authority and competing writer decisions. The
[browser scenario](../../../ops/tests/k6/scenarios/auth/browser-password-binding.js)
exercises the gateway with a bound browser session. The
[earlier guide](https://github.com/Djoe-Denne/IAMRusty/blob/9c25f5e6b6b2bee093b23189b31d719077049309/services/IAMRusty/docs/EMAIL_PASSWORD_AUTH_GUIDE.md)
documents retired routes and is retained for historical reference.
