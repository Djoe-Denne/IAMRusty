# Web signup and account settings

Status: **Proposed**, companion to [ADR-0416](../adr/0416-iam-browser-signup-and-link-finalization.md).
Applies alongside the [IAM browser session](iam-browser-session.md) and
[edge admission](browser-session-edge-admission.md) contracts.

## Entry and email signup

The entry at `/signup` offers creation or existing-account sign-in once per
attempt. Switching methods or returning from the provider preserves the attempt.
`/signup/complete` resumes GitHub signup; `/verify-email` can be opened in an
independent browser.

| Browser operation | Input and successful result |
|---|---|
| `POST /iam/api/browser/signup` | `{email,password}` → `202 username_required` |
| `POST /iam/api/browser/signup/complete` | `{username}` → `202 verification_required` |

Use the existing same-origin, TLS, one-use proof and no-store browser boundary.
IAM stores the purpose-limited registration continuation in the pending flow.
Neither operation authenticates the browser. The username step requests
verification. A definite `409 username_taken` leaves the continuation usable
for a different username with a fresh proof and produces no delivery intent.
The inbox screen offers resend without sign-in. Correct-password
attempts return browser `409 registration_incomplete` before username
completion, or `409 email_not_verified` after username completion on an
unconfirmed address. Neither result carries a continuation or opens a session.
The Web offers anonymous resend for `email_not_verified`. Unknown accounts
and incorrect passwords stay indistinguishable as `401 invalid_credentials`.
A valid verification link invites a separate sign-in; an expired link offers
resend. Preserve generic resend feedback and verify the actual link delivered
by Telegraph.

## GitHub signup

Use exact `POST /iam/api/browser/github/signup/{start,complete,confirm}` routes.
START returns `200 {authorization_url}` and binds Signup and the browser
proof key in the durable OAuth transaction. The existing
`GET /iam/api/auth/github/signup-callback` exchanges once, records bounded
state, and redirects with `303` to `/signup/complete` without credentials or
preparation secrets in the URL. COMPLETE returns `200 signup_required` with
editable `username_suggestion`, a nullable `email`, and `email_required`.
COMPLETE does not consume the signup preparation. CONFIRM takes `username` and accepts a
manually entered address only if the stored provider result supplied none.
Manual input stays unverified; provider verification applies to the exact
supplied address. An occupied address returns `409 existing_account`; an
already linked identity returns `409 provider_sign_in_required`. Neither
creates a draft, account, or link. Abandoned attempts leave only expiring
protocol state.

On confirmation, one IAM writer transaction consumes the preparation and
commits the account, primary address, provider link, browser session and
admission projection. Success returns the existing browser authenticated shape
and cookie after commit, without platform access or refresh credentials.
The existing AEAD preparation is keyed from the original private pending
reference using domain-separated HKDF-SHA-256 and the OAuth transaction UUID.
Persist only the preparation digest and ciphertext and the nonsecret
transaction association. Do not persist the derived key or send a preparation
handle to the Web. Consuming proof and rechecking the locked state remain
required independently of decryption.

## Profile and GitHub linking

`/account/settings` obtains saved profile values through the proof-bound account
read. Its `github_linked` boolean reflects the authenticated account's persisted
GitHub sign-in method, including one created at sign-up. It contains no provider
identifier or credential. The email is displayed as read-only. Use an exact resource proof for
`PATCH /iam/api/me`; send only changed fields. Omitted values remain untouched,
`avatar_url: null` clears the avatar, and cancel performs no write. Success
replaces the saved snapshot; failure preserves it and retains correctable edits.

Use exact `POST /iam/api/browser/github/link/{start,complete,confirm}` operations.
Use `{operation:"github_link_start"}`, `{operation:"github_link_complete"}`,
or `{operation:"github_link_confirm"}` with
`POST /iam/api/browser/session-challenge`; each corresponding operation
accepts `{}` plus its fresh established proof. The active session supplies the
account identity. START returns `200 {authorization_url}`. The existing
`GET /iam/api/auth/github/callback` dispatches the stored Link intent, prepares
the result without mutating the account, and redirects with `303` to
`/account/settings`. COMPLETE returns `200` with
`{state:"link_confirmation_required",provider:"github",provider_login,email}`;
`provider_login` and `email` are nullable display values. It does not consume
the preparation. A reload in the same bound tab or a transient preview failure
can request COMPLETE again with a fresh proof, without revisiting GitHub.
CONFIRM returns `200 {state:"linked",provider:"github"}` only after commit.

START and CONFIRM check established-session proof, current account epoch,
recent IAM authentication, current local factor evidence and transaction
binding. The approved maximum is ten minutes from successful authentication
through an established oodhive method, including any required second factor.
Authentication exactly at the configured age limit is stale. Renewal does not
reset recency. A factor enrollment change makes earlier evidence stale.
`[browser.link]` is disabled unless explicitly enabled. Enabled deployments
must set `maximum_auth_age_seconds` to a positive value no greater than `600`;
use `600` for the approved window.
For an explicitly configured deployment, inject the setting through
`IAM_BROWSER__LINK__ENABLED` and `IAM_BROWSER__LINK__MAXIMUM_AUTH_AGE_SECONDS`
alongside the established verifiable admission configuration. Link needs
Check's exact session-challenge route and the IAM writer's replay and trust
boundaries. Check refuses both legacy Link and Relink start routes when
issuing a generic browser resource challenge or admitting a browser proof;
browser clients use the staged Link routes.
`409 reauthentication_required` leaves ordinary
account access intact, invalidates the Link attempt and invites sign-in with
an established method. The user must then start a new Link attempt and
confirm it. A terminated or expired session still returns
`401 session_unavailable`.

Only explicit CONFIRM atomically adds the link and optional secondary address.
The primary address and existing methods stay unchanged. An existing GitHub
method is not silently replaced. `409 provider_already_linked` and
`409 provider_email_conflict` distinguish identity and address conflicts
without identifying another account. Cancellation, expiry and writer failure
leave account state unchanged.

A server-owned guided continuation from the shared choice or an occupied email
provides navigation, not authentication. Bind it after established-method
sign-in and any required MFA. The optional `guided_existing:true` on the
bootstrap challenge only requests a restriction: the server preserves it
through the authentication attempt and records it for Link admission.
The same Link flow checks that the account already has a verified address
**before** importing the provider address. The address being imported cannot
satisfy the gate. There is no reminder email.

### Link HTTP refusals

The three Link POST endpoints use the existing browser JSON envelope
`{"error":{"code":"...","message":"..."}}`, with static non-secret messages,
`Cache-Control: no-store` and `Referrer-Policy: no-referrer`. They accept only
an empty JSON object, not an account ID, provider subject or preparation handle.
The session cookie selects the account; IAM consumes the exact established
operation proof once before taking account/session/attempt locks.

- `401 session_unavailable`: the established session or proof is unavailable.
- `409 reauthentication_required`: authentication age or local factor evidence
  is stale; sign in again and begin a new attempt.
- `409 verified_address_required`: guided entry requires an already verified
  account address; the provider address cannot satisfy this prerequisite.
- `409 flow_unavailable`: the bound attempt, callback or preparation is unavailable.
- `409 provider_already_linked` or `409 provider_email_conflict`: safe conflicts,
  without another account's identity or address ownership details.
- `400 invalid_request`: malformed data or unexpected object fields.
- `503 authentication_unavailable`: disabled/missing Link policy or an
  unavailable dependency/writer, including uncertain commit.

The shared Login-or-Link callback consumes through one route-specific atomic
consumer. Its returned persisted flow marker and operation select staged Link,
browser Login or legacy handling; there is no second consume or legacy retry.
Signup and Relink retain their separate consumers. A staged callback prepares
only private state and redirects with `303` to `/account/settings`; privately
committed provider/address conflicts are subsequently returned by COMPLETE.
Cancellation returns the static `400 provider_cancelled` browser error; another
provider-reported error or missing code returns `400 provider_authentication_failed`; dependency failures
return `503 authentication_unavailable`. Callback binding refusals before mode
selection retain the shared OAuth error contract. No refusal reports a linked
state, issues platform tokens or changes ordinary account/session authority.
