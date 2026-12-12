# IAM password TOTP

STORY-004 adds optional authenticator enrollment for platform password accounts.
The `/iam` service prefix is included below. Provider sign-in, reset, logout and
existing session lifetimes are unchanged. Enrollment does not revoke sessions
already issued. No public ingress exception is added.

## Enrollment

All three operations require the authenticated platform owner; there is no
request account selector.

`GET /iam/api/me/totp` returns `{enabled,enrollment_available}` for that
same owner with `Cache-Control: no-store`. The writer reports an active
factor as enabled; an incomplete or expired enrollment never counts as
enabled. An eligible account with a password and completed registration can
start enrollment if no factor is active and IAM has a configured provisioning
key. The read does not return or decrypt
provisioning material and does not guarantee that the next write will succeed.

- `POST /iam/api/me/totp/enrollment` returns `201` with `enrollment_id` and a
  one-time `otpauth_uri`, with `Cache-Control: no-store`. A second start replaces
  only an incomplete enrollment. The app uses SHA-1 HMAC, six digits, a
  30-second step, and a random 160-bit unpadded Base32 secret. Pending setup
  expires after ten minutes without enabling the factor. Active credentials
  cannot be read or replaced through this API.
- `POST /iam/api/me/totp/enrollment/confirm` takes `enrollment_id`,
  `current_password`, and `code` (a string, including leading zeros). `200`
  with `{recovery_code}` and `Cache-Control: no-store` means the app step was
  consumed and the factor is active. Save the single-use backup separately;
  it cannot be read back. A bad password or a
  well-formed wrong code returns `401`; malformed input returns `422`. An
  absent, superseded, expired, or cancelled pending enrollment returns `404`
  after current-password proof.
- `DELETE /iam/api/me/totp/enrollment/{enrollment_id}` cancels the current
  matching pending setup with `204`. It cannot remove an active factor.

Web account settings uses these protected resources with a fresh exact
resource challenge and proof from the displayed account's browser key for
each GET, POST or DELETE. Web renders a QR code from the validated provisioning URI in the
browser and offers the key for manual setup. The URI, key, password and code
stay in page memory; rendering does not send the URI to a QR service. The QR
code and manual key disappear on confirmed activation or when setup is
cancelled. After an uncertain confirmation or cancellation, Web clears the
inputs and obtains current status with a fresh proof. No provider, cookie,
or password-recovery policy changes.

## Password sign-in

`POST /iam/api/browser/password` returns a pending `202 mfa_required`
after a valid password when the factor is active. Submit the code through
the bound `/iam/api/browser/mfa` operation. The same second step applies to
linked GitHub sign-in. An invalid or replayed code cannot persist a session
or return credentials. The current or immediately previous step is accepted
at most once, including activation. Wrong passwords do not disclose enrollment.
Five code submissions per resolved enrolled account within a 60-second
window are allowed; further submissions return `429`. A successful login
uses the [browser response](iam-browser-session.md). See
[account protection](browser-account-protection.md) for planned replacement
and lost-app recovery, including what happens to other sessions.

## Secret custody and deployment

`totp_key_file` (`IAM_TOTP_KEY_FILE` with the IAM environment loader) is the
path to a deployment-mounted file of exactly 32 random raw bytes. All IAM
instances that serve a writer must use the same dedicated key, separate from
JWT keys and database backups. Do not place key bytes in config, environment
variables, logs, or source control. Missing configuration blocks new
enrollments and makes active-factor sign-in unavailable, not password-only.
An explicitly configured unreadable or malformed key refuses startup.
An incorrect key fails authenticated decryption and cannot yield a session.

The local Kind chart accepts `applications.iamTotpSecret`, the name of an
existing Secret in the lab namespace with a `key` entry containing those
32 raw bytes. Only IAM receives the read-only mount. Keep the Secret reference
in the lab's public values across deployments, and retain the same key with the
lab's database. Creating or replacing the key is separate from changing the
application deployment.

Apply the migration before starting the new binary. Once any account enrolls,
neither the old binary nor the migration's destructive `down` is a supported
rollback: they cannot enforce existing factors. The `down` path is for
disposable test database teardown only. Key rotation and deployment to
long-lived environments are not part of STORY-004.
