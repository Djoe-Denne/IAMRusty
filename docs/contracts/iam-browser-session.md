# IAM browser session contract

- Status: **Proposed / Partial**, companion to [ADR-0415](../adr/0415-iam-browser-session-proof-binding.md).
- Baseline: `f4b0132a82f70aaef1c6954dd4eb6b67af06c001`.
- Scope: STORY-002 E1–E3; STORY-007 E1–E6 with GitHub first;
  STORY-010.01 C1–C4 / STORY-010 E4; existing password TOTP and recovery
  revocation. See [mesh admission](browser-session-edge-admission.md) for
  replicated reads and shared replay protection. The public browser-only
  boundary is defined in [ADR-0417](../adr/0417-browser-only-platform-user-access.md).

## 1. Authority and state

IAM owns credential checks, identity selection, local factors, pending flows,
browser sessions, deadlines and revocation. React consumes verified results.
OAuthConnect remains an external authenticator, not a session or account owner.

States are `anonymous`, `pending_password_factor`, `pending_provider`,
`pending_provider_factor`, `ready_to_finalize`, `authenticated`, and terminal
`cancelled`, `failed`, `expired`, `terminated` or `revoked`. Pending states are
not sessions and cannot authorize account reads, renewal or any existing API.

The immutable session authority comprises platform issuer, account UUID, current
authentication epoch, browser public key, issuance/absolute/idle deadlines and
termination state. Never select an account from client-supplied UUID/email,
principal headers, return navigation or proof claims.

Store reference/nonce hashes, not plaintext cookie references. Keys are public
JWKs at the server, private `CryptoKey` objects only at the browser. Account
security state remains in existing IAM records. Use writer transactions and
existing lock ordering; do not copy epoch/factor authority into a positive cache.

## 2. Exact HTTP and shell surface

Public origin means the configured external HTTPS scheme, host and port. The
runtime prefix is `/iam`; route names below include it. Reject trailing-slash
aliases, unexpected query parameters and unsupported methods on browser APIs.
Do not introduce a wildcard browser route.

- `GET|HEAD /login` and `/login/complete`: static shell, not authenticated HTML.
- `POST /iam/api/browser/challenge`: obtain a pending sign-in challenge.
- `POST /iam/api/browser/session-challenge`: obtain a challenge from the
  admission worker for the selected established-session operation.
- `POST /iam/api/browser/password`: JSON `{email,password,return_to?}` plus proof;
  authenticate or return `202 {state:"mfa_required",method:"totp"}`.
- `POST /iam/api/browser/github/start`: JSON `{return_to?}` plus proof;
  return `200 {authorization_url}` from the configured provider registry.
  The UI navigates only to that server-validated URL.
- Existing `GET /iam/api/auth/github/callback`: retain the registered provider
  redirect URI and existing transaction checks. Browser delivery mode is read
  from the consumed transaction, never chosen by a callback query.
- `POST /iam/api/browser/complete`: JSON `{}` plus proof; finalize the bound
  provider result, report its safe terminal failure, or return the TOTP-required
  response above. It must not re-exchange the provider code.
- `POST /iam/api/browser/mfa`: JSON `{code}` plus proof; completes either pending
  password or provider factor, according to server-owned pending state. The
  distinct tagged recovery actions never finalize a session.
- `POST /iam/api/browser/authenticator`: established browser operation for
  planned replacement. See [account protection](browser-account-protection.md).
- `POST /iam/api/browser/step-up`: established browser operation refreshing
  `step_up_verified_at` for high-blast-radius mutations (`< 300 s` freshness
  window). Requires an active TOTP code when TOTP is enrolled, or current
  email/password fallback strictly when no active TOTP factor is enrolled.
- `GET /iam/api/browser/account`: no query; protected account read plus proof.
- `POST /iam/api/browser/renew`: JSON `{}` plus proof. Extends the idle deadline
  only and never refreshes `step_up_verified_at`.
- `POST /iam/api/browser/logout`: JSON `{}` plus proof; current-session termination.

Successful finalization returns `200 {state:"authenticated",user,return_to}` and
sets the fresh session cookie after commit. An optional `recommend_totp: true`
is a one-time display instruction, not a change to the factor policy. `user` has the existing safe
`UserResponse` fields `{id,username,email,avatar_url}`. It contains no credentials.
The account read returns that existing response shape after running the real
`GetUserCommand` for the verified session principal. Renewal returns `204`;
logout returns `204` only after writer-confirmed termination and the mesh
admission barrier.

Other methods return `405`, unknown routes `404`. HEAD is permitted only for
static shells, not for new authentication or protected account operations.
Preserve the existing callback method contract separately; never make HEAD a new
browser-session issuance path.

## 3. Cookies and browser key capability

- Authentication cookie: `__Host-oodhive_session`, opaque 32 random bytes encoded
  base64url, `Secure; HttpOnly; SameSite=Lax; Path=/`, no Domain. Set Max-Age to
  the remaining absolute lifetime, at most 43,200 seconds.
- Pending-flow cookie: `__Host-oodhive_login`, independent random 32-byte value,
  same flags, Max-Age at most 600 seconds. It carries no authenticated authority.
  Do not repurpose the existing ADR-0412 nonce cookie as a session.
- Expire cookies with matching scope after completion/termination as appropriate.
  Reject ambiguous duplicate authentication/flow cookies.
- Production paths require HTTPS. An IAM listener that also serves HTTP must
  receive authenticated TLS peer metadata from the existing transport before
  admitting browser routes. Forwarded protocol headers cannot establish TLS.

Before submitting credentials or leaving for GitHub, create an ES256/P-256 key
with WebCrypto, private key non-extractable and signing-only; export only the
public JWK. Persist and retrieve the private CryptoKey through IndexedDB, sign a
probe and verify it, and confirm private-key export is refused. Retain the key
across the provider redirect and normal navigation. Script-readable storage
contains keys/public identifiers, not opaque session/flow cookie values,
passwords, OTPs, access tokens or refresh tokens.

Server nonce/proof verification is the authority for possession/freshness;
the client probe and `extractable:false` are not remote attestation. Do not
claim resistance to OS/profile cloning, malicious extensions or same-origin
script using the signer. Copying cookies/tokens without the key is the E4 case.
Enforce a restrictive script/CSP policy and no credential caching as defense
in depth, rather than describing non-extractability as an XSS defense.

Support is capability-based in current desktop Chromium/Edge, Firefox and
Safari/WebKit, subject to recorded qualification. If key creation, persistence,
restoration or signing fails, show `browser_binding_unavailable` and create no
session. Never fall back to a cookie-only session, exported key, fingerprint or
Bearer token. A lost session key requires fresh normal sign-in.

## 4. Challenge and proof profile

Use `DPoP: <proof-JWT>` constructed with the reviewed, exact-pinned `dpop` 2.1.2
package (MIT, no published runtime dependencies).
The cookie-session profile deliberately differs from OAuth DPoP access-token
transport: no `Authorization: DPoP`, no JS-readable access token and no `ath`.
Server nonce context supplies the session/flow binding instead. Do not advertise
RFC 9449 OAuth token-endpoint/resource-server conformance.

Proof JWS validation is a separate, closed profile. It must not relax or replace
the existing platform access-JWT issuer/audience/expiry validation configuration.

Pending sign-in challenge request JSON is `{operation,public_jwk?}`. Sign-in
operations are `password`, `github_start`, `complete` and `mfa`. Established
sessions use `session-challenge` for `account`, `renew`, `logout`,
`authenticator` and `step_up`. The `authenticator` operation authorizes planned
replacement; `step_up` authorizes interactive re-verification to refresh
`step_up_verified_at` (required `< 300 s` before the six high-blast-radius
mutations across IAM, Hive and Manifesto; missing or stale proof returns
`403` with `Cache-Control: no-store` and
`{error_code:"step_up_required",action,max_age_secs:300}`); lost-app
recovery instead uses `mfa` on the pending sign-in.
They map to the exact method/path pairs in section 2, not arbitrary supplied URLs.
`password`/`github_start` create a pending flow if necessary and require a public
P-256 JWK; other operations select the stored immutable key from the flow/session
cookie. A new sign-in attempt may replace a pending attempt, never rebind an
authenticated session. The ordinary adapter has one pending cookie. With
enterprise sign-in enabled, [work Login](organization-connections.md#browser-behavior)
uses a separate key and HttpOnly binding per attempt. Password, GitHub and
work Login share a short-lived writer generation. Only one successful
finalization may claim it. A losing attempt cannot set or clear a session.
Bounded scheduled cleanup also reclaims expired pending states and
unreferenced expired generations without a new browser visit.

Return `200 {nonce,key_id,server_time,expires_in}` with a fresh opaque challenge.
Pending flows use a random nonce; established sessions use the authenticated
envelope in the mesh contract. Both expire within 60 seconds. `key_id` is
the public-key thumbprint used to select the local CryptoKey,
not an authentication capability. The browser need not and cannot read the
HttpOnly reference. Nonce rows bind its hash, public key, operation, exact method,
canonical external URI, server issue/expiry time and consumed state. A challenge
never prolongs a pending flow/session or proves sign-in by itself.

Before application effects, the admitting IAM handler or Check worker must:

1. Apply TLS, origin, content-type and size checks, select the expected cookie
   kind, and find its unexpired state. Use the authoritative writer for
   lifecycle operations and the mesh proof and fallback for ordinary admission.
2. Require bounded compact JWS, `typ=dpop+jwt`, `alg=ES256`, public-only EC P-256
   JWK. Reject private JWK fields, alternate algorithms, remote key references,
   unsupported critical headers and ambiguous encodings. Verify using the JOSE
   library and the exact stored public key, not a key trusted from the JWT alone.
3. Check `htm`, `htu`, integer non-negative `iat`, bounded unpredictable `jti`
   and `nonce`.
   URI is the configured HTTPS origin plus exact route; these APIs have no query
   or fragment. Do not trust arbitrary forwarded host/proto values. Use the
   nonce's authoritative issue/expiry time for freshness, requiring the challenge
   to remain within its 60-second lifetime. Do not rely on the client clock or
   permit future-dated pre-generated proofs without that nonce. RFC 9449 permits
   server-nonce time to replace client `iat` comparison; the selected library
   generates `iat` from the browser clock. `server_time` is informational, not an
   instruction to override library claims or modify the browser clock.
4. Require the challenge's reference/key/operation/method/URI context to match.
   Atomically consume once in IAM for pending flows or in the shared replay
   ledger for established sessions. Expired, used and nonmatching challenges
   and proofs authorize no operation and cannot extend deadlines.
5. Recheck applicable writer fences or the mesh admission deadline and
   freshness before forwarding. A valid signature is not authorization.

No nonce consumption or mutation before a valid proof. A successful consume
followed by application failure is not retried with that proof. Challenge
refresh can be retried; mutations require a fresh proof and may be retried only
when their documented operation state makes that safe. A timeout is not success.
DPoP does not sign the HTTP body; HTTPS and same-origin controls protect request
transport. This profile does not claim to stop an attacker relaying a complete
fresh signed request before its first consumption.

## 5. Password and factor transitions

Password authentication uses the existing password lookup/verification,
confirmed/completed-account rules and all applicable attempt controls. Unknown
email and wrong password produce `401 invalid_credentials` with the same UI
message: “The email address or password is incorrect.” Neither creates a session,
returns account existence, or reaches an account read.

An empty password or one exceeding 4,096 UTF-8 bytes receives the same
generic refusal. Consume the operation proof and charge the rate limiter
first. Reject these inputs before account lookup or verifier work; they
cannot establish a password mismatch for the writer to record. A genuine
verifier failure on an admissible input still returns `503`.

After a valid password, an already-enabled local factor yields only a pending
factor state. Do not mint access/refresh credentials, insert an authenticated
browser row or emit a successful-login event at this point. Preserve a server
authentication snapshot, never the clear password. Finalization checks the
current password snapshot, epoch, account eligibility and enrollment; consumes
the existing TOTP step once and writes exactly one browser session atomically.
The existing password-factor issuance fence must not be weakened during reuse.

The factor endpoint accepts only the current bound pending attempt. Wrong,
absent, replayed or throttled codes create no session. Use existing TOTP
window/throttle/error semantics and distinguish a retryable code error from
invalid initial credentials in the UI. Do not implement enrollment, a replacement
OTP algorithm or recovery codes in this lot.

## 6. GitHub, E5 and alternate issuers

Browser START persists server-owned browser delivery mode, proof public key,
return target and pending-flow association along with the existing OAuth
transaction. Existing JSON START persists JSON delivery mode. No callback
parameter or arbitrary cookie can switch these modes.

Callback validates/consumes ADR-0412 state and browser binding before provider
completion, completes once, and resolves `(configured provider instance,id)` only.
Changed or absent provider email does not change accounts, stored addresses or
links. Unlinked identities, cancellation and provider refusal create no account,
link or session. Preserve their existing mutation boundaries and replay refusal.

Browser callbacks redirect `303` to constant `/login/complete`, with no token,
session reference, pending capability or provider error detail in the Location.
The pending flow records a safe outcome. A signed completion request retrieves
that outcome; a callback alone cannot establish an authenticated session.

GitHub OAuth v1 supplies **no accepted current-sign-in MFA evidence**. Treat
GitHub's enrollment boolean, any profile field, verified email and successful
OAuth as insufficient. E5 remains a conditional rule: this PR does not invent an
accepted provider. At finalization the server queries current local TOTP state:
enabled means a valid local code is mandatory; off means no fallback code prompt.
Provider-factor proof and final persistence must recheck enrollment/epoch/linked
identity eligibility and consume the local step atomically where required.
Use existing TOTP storage/algorithm; extend its typed authority rather than
fabricating a password-specific proof for provider users.

The shared OAuth login issuance boundary enforces required local factors
for all callers. Restarting at an alias or another instance cannot bypass
that check. Retire the platform user token-producing callback outcomes when
their supported sign-in replacements are qualified. Preserve OAuth
transactions and separate Link and Signup authority. Neither a pending
registration credential nor an external provider token is a browser session.

## 7. Protected admission, edge and direct navigation

Use exact routes and the trusted gateway principal boundary in the
[mesh admission contract](browser-session-edge-admission.md). The admitting
worker receives the cookie, proof and request metadata required for the
decision. Exact IAM lifecycle endpoints keep their autonomous guard.

For `GET /iam/api/browser/account`, Check admits a replicated session and the
destination executes `GetUserCommand` for the verified principal. Neither a
client-supplied principal nor a cached React identity grants access. Direct
ingress cannot bypass the mesh admission boundary.

Add only the two login shell paths to static runtime and delivered edge shell
allowlists. Keep static requests credential-stripped, assets file-only, missing
assets/API paths 404 rather than HTML, and existing API authorization unchanged.
Qualify both direct `/login` and callback landing reload through HTTPS/Envoy.
Update applicable repository Compose/Kind delivery instructions/configuration;
an operator's copied configuration is not automatically updated by a React build.

For the repository Compose mesh, the `web` service and Envoy's static route
serve the UI. Use the exact browser-facing HTTPS origin and configure the
GitHub login redirect on that origin at
`/iam/api/auth/github/callback`. Use the corresponding configured platform issuer
and trust the existing edge certificate and client-certificate policy. The Kind
mesh overlay delegates the IAM browser API; its standard OAuth qualification
does not deploy the Web artifact. A hosted Web qualification must serve the
release artifact at the same HTTPS origin as IAM's browser endpoints.

`return_to` is accepted only at START/password entry, normalized to a relative
same-origin application route and stored in the bound flow. Reject schemes,
authority-relative URLs, backslashes, controls, encoded bypasses and API/asset/
authentication destinations. Accepted destinations are `/`, `/status` (including
its supported trailing slash), `/account/settings`, and
`/projects/<canonical-lowercase-project-uuid>`. A project return is the exact
pathname, with no trailing slash, additional segments, query or fragment. No
external URL, callback input or unsigned state changes that value.
Missing or invalid targets use `/`. Broader originating routes can be admitted
only when those actual application routes exist.

After finalization the client navigates to the server's normalized target;
normal destination authorization still applies. Navigation is not an access
grant. A destination that is unavailable/forbidden retains its ordinary status;
this lot does not define a new product fallback for that separate case.

## 8. CSRF, response and error policy

Browser endpoints are same-origin only, never credentialed cross-origin CORS.
Require an exact configured Origin on POST and JSON content type. Every
authority-bearing operation, including password login and logout, requires a
fresh proof. The challenge endpoint is the explicit bootstrap exception: it
requires origin/metadata checks and rate limits but not an earlier proof, and
its response cannot authorize an operation without the bound key.
Reject cross-site `Sec-Fetch-Site` on all browser endpoints. For the protected
GET, reject a foreign Origin if present and require Fetch Metadata `same-origin`;
the custom proof header and one-use challenge are also mandatory. Do not treat
SameSite as the CSRF oracle. Callback is the separate exact OAuth exception:
state + transaction/browser binding authorize it, not missing-origin tolerance
on the other browser routes.

All browser API responses (including challenges, errors and redirects containing
auth results) use `Cache-Control: no-store`; no service-worker credential cache,
browser storage token persistence, URL credential handoff or sensitive logging.
Set a restrictive Referrer-Policy on callback/completion and avoid rendering
provider raw error details. Provider protocol code/state may reach only their
registered callback as required by ADR-0412, never an application return URL.

Stable browser error envelope is `{error:{code,message}}`, with safe messages:

- `400 invalid_request`, `provider_cancelled` or `provider_authentication_failed`;
- `401 invalid_credentials` for initial password failure; `401 session_unavailable`
  for unknown/expired/revoked/terminated session or missing/wrong binding, without
  exposing which check failed;
- `400 invalid_code` for a rejected pending local code;
- `403 csrf_rejected` for origin/metadata refusal;
- `409 flow_unavailable` for stale, superseded or consumed pending flow;
- `429 too_many_attempts` with bounded Retry-After, reusing existing factor rules;
- `503 authentication_unavailable` for writer/crypto/key-service unavailability.

Successful challenges carry no user/account-existence data. Session/reference,
nonce, proofs, OAuth code/state, password, code and seed must be redacted from
logs, traces, exceptions, snapshots and public test artifacts.

## 9. Lifecycle, resource bounds and failures

Use server time: absolute deadline 12 hours from final authentication, idle
deadline 30 minutes from issuance or the last successful renewal, pending flow
10 minutes from creation, challenge 60 seconds. Deadlines are inclusive:
`now >= deadline` is expired. Renewal updates idle time only, never absolute time,
never expired/terminated state and never the immutable browser key.

There is no browser access-JWT lifetime or automatic token polling. Only
explicit, activity-driven bound renewal updates idle time. Ordinary reads,
challenge fetches, failed proofs, pending MFA and background timer traffic
cannot keep a session alive. Cookie expiry is advisory.
No persistent-session preference UI is introduced.

Logout atomically ends the current row and waits for the mesh admission
barrier before `204`. An uncertain or failed logout is shown as unconfirmed;
a retry uses a fresh proof.
The logout response does not write or clear the session cookie: a delayed
response from an ended session must not erase a replacement cookie. The old
reference is inert after confirmed termination, until expiry or a new sign-in.
The initiating browser clears only the ended session's local binding and hint.
Confirmed logout leaves public pages open and replaces protected settings with
the public home, unless a newer session has replaced the one being ended.
Missing/lost keys permit local data clearing and normal sign-in, not server-side
rebinding/renewal. Never delete a key before a confirmed logout if retry is needed.

Renewal checks current row state and epoch at the writer. A reset request alone
changes nothing; a successful reset stops renewal immediately and new mesh
admissions within five seconds. The mesh contract governs checkpoint
freshness, bounded authoritative fallback and fail-closed behaviour.
Unavailability does not extend the session or assert logout.

Use a 5-second local HTTP operation deadline and at most a 3-second writer
budget within it. In replicated mode the HTTP budget is 8 seconds for
logout and 9 seconds for `authenticator` and `mfa`. The latter two wait
5 seconds after commit only on a successful factor change, as described
in the [account protection contract](browser-account-protection.md).
Provider callback completion has a separate 30-second total
deadline, also respecting existing shorter connector deadlines and the pending
lifetime. Cancellation/timeout cannot commit a late visible
success response. If commit succeeds but response is lost, the operation stays
committed; replay creates no second session. A later fresh challenge/completion
must report consumed state rather than repeat credential issuance.

Bound body size to 16 KiB, proof to 8 KiB, JWK to 2 KiB and jti to 128 characters.
At most eight unconsumed pending-flow challenges; a new request above that
limit returns `429` rather than silently discarding an active challenge.
Established-session challenge issuance does not allocate pending rows.
Replacing a pending flow invalidates that old flow's challenges.
Challenge admission uses an instance-local 60/minute limit per client address.
For authenticated mesh gateways, use the last address added by the edge to its
bounded `X-Forwarded-For` list after verifying the configured mTLS gateway
identity. An explicit trusted-proxy IP policy takes precedence. [Envoy appends
its downstream connection address](https://www.envoyproxy.io/docs/envoy/v1.31.8/configuration/http/http_conn_man/headers#x-forwarded-for).
Browser password verification shares the source, normalized account, and
concurrency budgets of the existing password endpoint. Independently,
cap each instance at 1,000 pending flows and 10,000 live challenges, with
finite pool/concurrency limits. These are engineering defaults, not a DoS
resistance claim or a new account-wide lockout. Cleanup removes expired rows in
bounded batches and cannot be necessary for correctness. Do not introduce
infinite-lived replay state or unbounded in-memory queues.

## 10. Fixed observable qualification cases

Use isolated synthetic accounts and independent browser contexts; never copy
real user credentials or test another system. Tests below are defensive contract
checks. Fixture-only Web tests cannot qualify real IAM/edge admission.

- **B01 — capabilities:** each advertised browser generates/stores/restores a
  non-extractable key, signs after navigation, fails export, and completes a
  server-verified proof. Record browser/engine and versions; native Safari
  qualification is distinguished from WebKit automation.
- **B02 — password E1/E2:** completed/confirmed account signs in from `/status`
  and returns there; direct `/login` returns home. Both read real IAM account
  data through HTTPS/Envoy. No token JSON/storage/URL leakage.
- **B03 — password E3:** unknown email and wrong password yield the same error
  and UI copy; no authenticated row, cookie, event or protected account access.
- **B04 — password TOTP:** correct password alone yields pending state; wrong,
  missing/replayed/throttled code cannot issue. Valid code consumes a step and
  issues one session; existing password/TOTP regression suite remains relevant.
- **B05 — GitHub identity:** linked subject signs into its original account with
  absent/different email; saved addresses/links stay unchanged. Unlinked subject
  cannot register, link, receive credentials or read the account.
- **B06 — GitHub cancellation/failure:** bound callback consumes once, does not
  exchange on cancellation, writes no login session and shows a retryable safe
  result; complete cannot turn it into success.
- **B07 — GitHub E5/E6:** local factor off signs in without a code. Local factor
  on cannot obtain any session/credentials before a valid code. Provider
  enrollment/extra profile flags never bypass the local code. State explicitly
  that this provider has no accepted fresh-MFA evidence; do not label it verified
  provider-MFA coverage.
- **B08 — alternate issuance:** callbacks, repeat START, aliases and shared
  finalizer calls cannot obtain sessions for a factor-required account before
  that factor is satisfied. Retired platform Bearer and refresh credentials
  cannot regain access; preserved organization and workload channels stay distinct.
- **B09 — E4:** browser A's full session cookie set copied into independent B,
  with no A key, cannot read the account or renew, even with newly requested
  challenges or a B-generated key. A still succeeds. Missing/wrong/lost key,
  consumed proof and expired nonce are all refused.
- **B10 — context/replay:** wrong operation/method/URI/session/key, altered
  proof, malformed time, expired server nonce and cross-replica repeated nonce
  have no authority;
  two concurrent finalizations issue at most one authenticated session.
- **B11 — CSRF:** foreign-origin login, MFA, renewal and logout plus cross-site
  protected reads are refused, not merely blocked by React/CORS. Callback keeps
  its separate state/binding requirements.
- **B12 — lifecycle:** before/at idle and absolute deadlines, renewal bounds,
  missing cookie and writer outage; no unbound access or positive-cache fallback.
- **B13 — termination:** confirmed logout removes protected access and renewal
  across tabs; a failed/uncertain logout is not displayed as confirmed.
- **B14 — recovery:** real existing reset commit revokes A's browser session
  and renewal; reset request alone does not. Race reset against pending MFA and
  finalization; stale epoch/snapshot cannot issue a usable new session.
- **B15 — edge:** direct/reloaded `/login` and `/login/complete`, real protected
  account through HTTPS/Envoy without request-triggered IAM admission or
  writer session operations, upstream and untrusted principal-header denial,
  bounded fallback, and unknown API/missing-asset 404.
- **B16 — UX and return:** accessible password/provider/code/error/pending/
  signed-in/logout states; unsafe return values land home, not external URLs.
  User reviews rendered pages/screens while feedback can affect the PR.

Evidence must name source revision, exact route and deployment configuration,
browser versions, real versus mocked provider, commands and verdicts. A mocked
GitHub fixture can qualify our protocol/policy behavior, not GitHub's actual MFA
or a live provider campaign. No tests were run to create this contract.
