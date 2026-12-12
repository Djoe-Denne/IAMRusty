# Account protection delivery

[PR #127](https://github.com/Djoe-Denne/IAMRusty/pull/127) implements
[the account protection contract](../contracts/browser-account-protection.md).
The implementation candidate is `7896ab861865c848a2a91b2aef2207c5ce60430a`,
based on `cf46e1f6eb0f93182ce4271224592b01bbd62f06`, with RustyCog pinned to
`ac75533b43e39702a73160bdd76e71ca100c7ff0`.

## Acceptance evidence

The [Web scenarios](../../web/e2e-login/account-protection.spec.ts) use
synthetic accounts and API responses. The owner approved the initial seven
screens and the three revised Chrome captures with masked setup material.
The native suites exercise real IAM, PostgreSQL and Telegraph. Only the
outbound GitHub collaborator is simulated in the provider fixtures.

### STORY-008 — saved addresses

- **E1, E5:** the [profile HTTP tests](../../services/IAMRusty/tests/profile_email_verification.rs)
  check the exact stored recipient, separate digest, expiry, explicit resend
  and cooldown. [Telegraph](../../services/Telegraph/tests/profile_email_verification_event_test.rs)
  delivers the link to the selected mailbox. Opening or rejecting a link
  issues no email. The browser fixture checks the send and resend counts.
- **E2:** `same_account_confirms_exact_saved_address_without_enabling_login`
  compares account state before and after confirmation. The hosted request
  and confirmation cases use the unverified secondary from provider linking;
  their parent checks the proof on that exact row, original signup flag and
  one private outbox intent.
- **E3, E4:** the native tests exercise wrong owner, replacement, expiry,
  already-used and changed address cases. Chrome checks same-tab sign-in,
  explicit confirmation, neutral rejection, a second link pasted into the
  open tab, and navigation away from the prompt.

### STORY-009 — optional recommendation

- **E1, E3:** the owner chose the existing transition to disabled password
  sign-in after ten consecutive definitive mismatches. The native
  [password recovery case](../../services/IAMRusty/tests/auth_password_reset.rs)
  exercises that transition, verified reset, the notice on the first
  successful sign-in and its absence on the next. The
  [one-row argument](../contracts/browser-account-protection.md#addresses-and-the-sign-in-notice)
  covers grouped alerts and concurrent claims. The owner approved this
  positive evidence boundary separately from the deployed exclusions.
- **E2:** the browser cases check navigation to activation, leaving without
  activating, and explicit dismissal while account settings remain usable.
- **E4:** `active_factor_clears_and_suppresses_password_notices` independently
  checks removal at activation, suppression at sign-in and suppression at the
  qualifying transition. Hosted cases check a single mistake, reset alone
  and protected sign-in.

### STORY-013 — planned replacement

- **E1–E3:** the [rotation tests](../../services/IAMRusty/tests/support/authenticator_change.rs)
  reject preparation on the original session, require a fresh sign-in with
  the old app and compare the active enrollment before and after invalid
  and valid confirmation. They check a distinct old-app display against
  the replacement. Chrome also verifies Back before reauthentication.
  Cancellation removes only the staging row; the active enrollment is
  written only in the common successful confirmation transaction.
- **E4:** the native outbox check requires one intent to the primary even
  with a lower-sorting verified alias. The shared recipient tests below
  cover the other branches. Invalid confirmation has no success intent.
- **E5:** two sessions remain valid after invalid confirmation; only the
  reauthenticated one remains after commit. A fresh account read succeeds
  there and renewal fails on the earlier session.

### STORY-014 — lost app

- **E1:** [initial enrollment](../../services/IAMRusty/tests/auth_totp.rs)
  returns a non-cacheable backup. The [activation UI test](../../web/e2e-login/browser-binding.spec.ts)
  checks that the code is offered once, then removed. The UI explains
  separate storage and supports keyboard selection.
- **E2–E4:** the rotation tests exercise cancellation without consuming
  the backup, a subsequent confirmation, refusal of the used backup and
  retired app, and ordinary sign-in with the new app. The
  [linked provider cases](../../services/IAMRusty/tests/support/browser_github_session.rs)
  also exercise recovery after GitHub sign-in. A password reset does not
  issue or replace an authenticator backup.
- **E5:** the native writer reports zero current-epoch sessions after
  recovery. The [epoch argument](../contracts/browser-account-protection.md#wire-contract-and-invariants)
  bounds stale admission at the success response, even if replication
  stalls. The new session requires a separate normal sign-in.
- **E6:** provider recovery selects the first eligible secondary, including
  exact saved-row verification, and emits no intent without a verified
  destination. The SQS/SMTP fixture checks one recipient, the configured
  subject, and the notice in both MIME alternatives.

## Verification

Windows-native `ops/tests/it-native.ps1 -Suite iam -TestBinary <binary>`
passed `auth_totp` (9), `auth_password_reset` (28), `profile_email_verification`
(4), and `browser_session` (34). The same launcher with `-Suite telegraph`
passed `profile_email_verification_event_test` (7). These totals include
fixture checks. The separate opt-in OpenAPI check was ignored. The first
Telegraph run exposed a missing flat-event mapping; the next reached the
intended mailbox but compared raw MIME wrapping. Both alternatives passed
after unfolding soft line breaks. Across all native attempts, all 23 owned
fixtures were removed; no pre-existing container was deleted.

Initial library checks passed 366 IAM and 37 ext-authz tests. The default
IAM test targets compiled. The all-feature test check selected the optional
Kafka test without `TestKafkaFixture`; it is not counted as passing.
Rust formatting and the architecture check passed. Targeted Clippy checks
reported no Clippy diagnostics on the changed files.

The final selected library run first stopped at archive creation with
Windows error 112 (disk full); no tests ran in that attempt. On a fresh
temporary target with incremental compilation and debug symbols disabled,
the same default-feature tests passed: IAM application 22, IAM HTTP 93 and
Telegraph infrastructure 5. The IAM counts overlap the initial library run.

In `web/`, `npm run lint`, `npm run typecheck`, `npm run build` and
`npm run test:coverage` (83 tests) passed. The build retained a size warning.
`npm run test:login` passed 63 Chrome cases, followed by both STORY-009
cases including the newly added dismissal test. The browser fixtures do
not prove server-side authority. Offline k6 verification included 110
Python tests and 12 Node checks; the changed recovery probe was also rerun.

## Hosted qualification

[CI 48988075760, attempt 1](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48988075760)
passed at implementation head `7896ab861865c848a2a91b2aef2207c5ce60430a`,
including Web build and Envoy smoke, SonarCloud and `CI scope and result`.
The four saved binaries came from IAMRusty, OAuthConnect, Ext Authz and
Monolith. The [full campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48988573832)
used attempt 1 of that producer on merge preview
`0c1008a450d2ea648e7257320b641f782b3256f0`. Its final revision check passed.

The [sanitized receipt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48988573832/artifacts/16622694727)
matched SHA-256 `220f81a01de33007baab2acaeff993a79840b376da90768a27c9ee1de681c34a`.
Replaying the repository's evidence receiver against the exact catalogue
accepted **223/223 named checks in 13 scenarios**. The parent correlations,
Chromium sandbox, SAN restoration and independent cleanup passed with zero
owned resources running. The
[packaging receipt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/48988573832/artifacts/16622669762)
matched SHA-256 `1412b51a45ecf01f3000783e6dba12e954269b8d1046bfea1257091882223f70`.

- `auth-profile-email-request` and `auth-profile-email-confirm`: 6 checks
  and 12 requests each, including explicit resend, confirmation and reuse.
- `auth-browser-totp`: 40 checks in 68 requests, including both changes,
  the surviving session, retired app, sessionless recovery and fresh sign-in.
- `auth-browser-password-binding`, `auth-browser-recovery-cutoff` and
  `auth-browser-totp` include the three negative recommendation checks.
  The deployed run makes no claim to the positive alert transition.

PR #127 merged as `136e574ecb3cc0c71a9a0a7d6673c460ed0eac7c` before the
story updates were published. The tested preview and the merge have the
same two parents and the same Git tree,
`2f06fc85e00eac3e31db8a99b541cc8d2b784af4`. The documentation follow-up
records this evidence and closes the four stories. It makes no runtime
or test changes.
