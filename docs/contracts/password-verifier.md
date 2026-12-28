# IAM password verifiers

STORY-022.02 uses the `STANDARD` profile on fresh installations. The
standalone service and monolith share the same IAM composition root.
Hardware-backed profiles remain unavailable. Service capacity is tracked
separately in STORY-036. No legacy PHC or token compatibility path is provided.

See [change or reset a password](../functional/identite.md#your-oodhive-password)
for the browser steps and [service configuration](../guides/enterprise-setup.md#operate-the-iam-password-authority)
for the distinction between this authority and organization project keys.

## Installed boundary

Select `[password_verifier]` explicitly in the IAM configuration. See
[example.toml](../../services/IAMRusty/config/example.toml). The HTTPS origin
is a canonical scheme and authority, with no trailing slash, credentials,
path, query or fragment. Supply absolute, distinct `ca_file` and `token_file`
paths. Neither application configuration nor the IAM database holds the
underlying HMAC key. Use a new, non-nil `key_id` per independently provisioned
key and retain it across versions. It is an operator-assigned identifier,
not an attestation from the provider. The provider origin, CA and fixed key
name must identify the intended authority for the lifetime of that ID.

`STANDARD` uses a dedicated OpenBao 2.6.2 Transit key named `iam-password`,
type `hmac`, 64 bytes, generated inside the authority. Require `derived`,
`imported_key`, `allow_plaintext_backup`, `deletion_allowed` and `exportable`
to be false. Do not reuse the organization wrapping, session, TOTP, OAuth or
signing identity. Restrict the IAM role to the following capabilities:

```hcl
path "transit/keys/iam-password"            { capabilities = ["read"] }
path "transit/hmac/iam-password/sha2-512"   { capabilities = ["update"] }
path "transit/verify/iam-password/sha2-512" { capabilities = ["update"] }
```

Provisioning, rotation, backups, unseal, key configuration and policy
changes belong to the separate operator. Restrict network reachability
and apply independent per-identity operation quotas at that boundary.
A role able to invoke the MAC operation is sensitive even without export
permission. Do not grant the role to the database, reporting or backup
identities. The self-hosted software provider does not protect against a
privileged compromise of its own host.

Set `tls_group = "X25519MLKEM768"` for the explicit software baseline.
The client uses only TLS 1.3, `TLS_AES_256_GCM_SHA384`, that hybrid group,
the supplied CA bundle, host verification, no proxy, no redirect and no
automatic retry. Session resumption is disabled. The process reads the role
file on every call; it accepts one final newline. Publish a new token
file atomically before expiry and revoke its predecessor. Replace the
service configuration and restart to change the CA bundle, origin, key
identity, version or overlap. An operator requiring `SecP384r1MLKEM1024`
must leave this path disabled: the pinned client and provider combination
does not support that policy. The client never retries with a weaker group.

IAM refuses `HARDENED` and `MAX` because the hardware-backed adapters
are unavailable. Missing profiles and unrecognized parameters cannot
select a default. Only fixture-enabled builds in a non-verified security
mode can explicitly request `isolated_fixture`. Its process-random key,
distinct record prefix and lack of persistence make it unsuitable for a
deployment. The hosted browser campaign uses `standard`.

### Operator inputs

For either Compose entry point, set `OODHIVE_IAM_VERIFIER_DIR` to an
absolute private directory outside the checkout. The default is the
`oodhive-iam-verifier` sibling of the repository. Supply:

- `profile.env` with `IAM_PASSWORD_VERIFIER__ORIGIN`,
  `IAM_PASSWORD_VERIFIER__KEY_ID` and `IAM_PASSWORD_VERIFIER__VERSION`.
  Set `IAM_PASSWORD_VERIFIER__PREVIOUS_UNTIL` only for an approved overlap.
  Keep this file limited to non-secret metadata. It is optional at Compose
  parse time so infrastructure-only commands work without an IAM profile.
- `runtime/ca.crt` and `runtime/token`, readable by IAM's UID 1000.
  Only the IAM container mounts `runtime`, read-only at `/run/iam-verifier`.
  IAM requires a complete profile and a valid CA. Missing role material
  denies password operations. The origin must be reachable over HTTPS
  from IAM and match the provider certificate.

The [Kind mesh](../../ops/deploy/apps/overlays/kind-mesh/README.md)
consumes the same settings through a dedicated Secret supplied by the
operator. The [native Kind chart](../../ops/deploy/charts/kind-minimal/README.md#iam-password-protection)
uses its private application configuration directory. Both keep two
workers and a 1,536 MiB IAM memory limit. Replace the role file atomically.
Restart IAM when changing boot-time settings, including the CA or version.

For a native host or the monolith, export the same metadata and set
`IAM_PASSWORD_VERIFIER__PROFILE=standard`, `IAM_PASSWORD_VERIFIER__WORKERS=2`,
`IAM_PASSWORD_VERIFIER__TLS_GROUP=X25519MLKEM768` and absolute host paths
in `IAM_PASSWORD_VERIFIER__CA_FILE` and `IAM_PASSWORD_VERIFIER__TOKEN_FILE`.
The shared config loader recognizes the `IAM_` prefix and `__` separators.
Never pass the role value or underlying key in an environment variable.

## Bytes, limits and failure decisions

Use the shared `password-kdf` implementation: Argon2id version 19,
131,072 KiB (128 MiB) per operation, three passes, four logical lanes,
16 fresh random salt bytes and 32 transient output bytes. The fixed profile
does not interpret costs from a credential. The per-request workspace,
owned input copy, derivation and MAC input are cleared on drop; worker
workspaces are pooled and zeroized before returning to the pool or releasing
the worker permit. This does not claim complete erasure of compiler, HTTP or
TLS library buffers.

The stored ASCII record is bounded to 255 bytes. It consists of a header,
a dollar sign and the provider's versioned HMAC tag. The header starts with
a literal `$` and uses `$` between all six fields:

1. `oodhive-v1`
2. `standard`
3. `argon2id-v19-m131072-t3-p4`
4. The canonical lower-case hyphenated key UUID
5. The canonical decimal key version
6. The unpadded base64url salt

The protected input is the header bytes, one zero byte, the **writer's**
16 account UUID bytes and the 32-byte derivation. Base64 encodes this
input only for the fixed Transit request. The stored tag must identify
the same version and contain exactly 64 base64-decoded bytes. No raw
derived value, plaintext password or self-sufficient PHC is persisted.
The database and application backup roles must exclude operator files and
provider state. A database-only disclosure still exposes account metadata
and protected records. Revoke the relevant roles and require recovery when
independent control of the protection key is lost.

Each password decision admits at most `workers` concurrent KDF operations per
instance (1–8) and releases the KDF permit immediately after derivation and
workspace zeroization, before the post-KDF Transit MAC/verify HTTP calls.
Two workers require 256 MiB for workspaces alone; the local and hosted IAM
fixture budgets stay within 1536 MiB including overhead. Admission has no
waiting queue. A blocking worker holds its permit through erasure even if the
request times out or is cancelled. The worker deadline is 12 seconds; each
provider call allows two seconds for connection establishment within four
seconds total. These are component bounds, not an end-to-end response guarantee.

Each call rereads the role file. A separate pool with one permit per
configured worker bounds these blocking reads. There is no waiting queue.
The caller stops waiting after two seconds. A cancelled or timed-out
read keeps its permit until the blocking worker exits. No role is cached.

**Known limitation (2026-12-20).** The owner accepts the current
two-worker restriction. The 60 successful logins/s objective remains
unqualified and belongs to the separate STORY-036.
An established session can read its account without acquiring a password
worker. The default HTTP admission pool has eight permits for rate-limited
operations, including password sign-in. Its default 60-second window
allows 30 attempts per source, 10 per account and 60 browser challenges
per source. Clients sharing a source also share its budgets. A challenge
and a signed account read are separate requests. Check the effective
deployment configuration before sizing a particular installation.

Metadata is checked before work and after the MAC operation. A normal
write or verification therefore makes three provider calls. The provider
performs comparison. A malformed record, unavailable key, expired overlap
or capacity refusal cannot become a password mismatch or authorize a
session. For a password of 1–4,096 UTF-8 bytes, unknown, passwordless and
disabled accounts also incur bounded work. Outside those bounds, the
browser returns `401 invalid_credentials` after proof and rate admission
without consulting the account or the provider and without debiting a
password mismatch. The browser API returns the same generic response for
a mismatch and `503 authentication_unavailable` for unavailable verification.
Independently valid sessions still require their own fresh proof, writer
and revocation checks.

## Rotation and retirement

1. For a planned change, prepare the next configuration with the same
   `key_id`, the next `version` and an absolute UTC Unix `previous_until`
   strictly in the future, at most 86,400 seconds from startup. Omit the
   overlap altogether for emergency withdrawal. Never authorize a compromised
   version during a planned overlap.
2. Rotate the key as operator. Select the new version for issuance. An
   instance whose configured current version differs from the authority's
   latest version refuses password work. Coordinate the switch; this can
   create a temporary sign-in interruption. An explicit overlap permits
   only the immediate predecessor, subject to the provider's minimum
   verification version.
3. After successful verification of the older record, IAM generates a
   new salt and verifier. The PostgreSQL writer replaces exactly the old
   binding at the expected account epoch with password sign-in enabled.
   A competing change, disablement, reset or upgrade cannot be overwritten.
   Reprotection alone does not reset failure counts, advance the epoch,
   authorize MFA or create a session. The usual final writer fence remains.
4. Remove the overlap and advance the provider's minimum versions. The
   old key cannot be selected by reverting the application configuration.
   An account that did not return needs the existing verified recovery
   route. Restoring an old database never grants permission to reopen a
   retired version. Preserve the existing recovery and revocation policy.

WorkConnect uses the same fixed derivation only for the in-memory integrity
check of an operator-mounted directory reader secret. A short-lived,
independently generated HMAC key detects reuse while building a registration
catalogue. No enterprise user password is stored by this mechanism.

## Verification

`auth_password_authority` is a dedicated opt-in native target. With
`OODHIVE_TEST_BAO` set to the verified OpenBao 2.6.2 executable and
`OPENSSL` set to the trusted OpenSSL binary, use the approved native
runner `ops/tests/it-native.ps1 -Suite iam -TestBinary auth_password_authority`.
Only the selected provider test binary enables its ignored test in CI.
`session_writer_concurrency` covers competing upgrades, changes and
disablement. The hosted `auth-browser-password-binding` scenario exercises
the gateway and independent credential authority.

References: [RFC 9106](https://www.rfc-editor.org/rfc/rfc9106.html),
[OpenBao Transit API](https://openbao.org/docs/2.6.x/api/secret/transit/),
[ADR 0316](../adr/0316-password-recovery-session-liveness.md) and
[ADR 0417](../adr/0417-browser-only-platform-user-access.md).
