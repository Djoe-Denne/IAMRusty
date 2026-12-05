# ADR-0415 — IAM admits browser sessions with fresh key-possession proofs through a narrow browser adapter

- Status: **Proposed**
- Reality: **Partial**
- Date: 2026-12-05
- Deciders: pending the owner's recorded decision on this proposal
- Milestone: Web sign-in / IAM; not Apparatus
- Supersedes: none; proposes an additive browser boundary and a factor-policy tightening of existing provider login
- Superseded by: none
- Source baseline: `f4b0132a82f70aaef1c6954dd4eb6b67af06c001`
- Contract: [IAM browser session](../contracts/iam-browser-session.md)
- Scope: STORY-002 v1 E1–E3; STORY-007 v1 E1–E6, GitHub first; STORY-010.01 C1–C4 and STORY-010 E4; reuse STORY-004's existing local TOTP and ADR-0316 revocation authority.

`Proposed` records the selected engineering design. The password adapter has
direct IAM HTTPS/PostgreSQL test evidence. Full provider, factor, lifecycle,
and deployed edge qualification are tracked separately.

## Context

IAM already owns passwords, linked-provider resolution, TOTP, OAuth transactions
and durable authentication epochs. Password and provider HTTP success currently
return access/refresh JSON (`services/IAMRusty/http/src/handlers/auth.rs`,
`login`, `handle_login_callback`). ADR-0412's nonce cookie binds an OAuth
transaction; it is explicitly not an authenticated browser session.

At the source baseline, the Web runtime is a static asset server. Its shell
and the repository Envoy route allow only `/`, `/status` and assets. Existing
protected API admission uses Bearer credentials and/or gateway-established
principals. Merely adding a cookie or
displaying a React user object would not implement protected admission.

STORY-010 E4 requires that copying session cookies/tokens alone cannot authorize
another browser or renew there. Cookie flags do not prove this. WebCrypto's
non-extractable flag does not by itself prove request freshness or hardware
binding. DBSC's documented fallback and deployment constraints cannot supply a
universal fail-closed browser boundary.

Provider Login is already linked-identity-only in the inspected source, including
changed/absent provider email. However, the application OAuth login use case
issues a session without the local-factor gate used by password login. GitHub
OAuth profile data does not establish accepted, fresh MFA for this sign-in.
Keeping an alternate token-producing callback would defeat the new UI's MFA gate.

## Decision

### 1. Add an IAM module, not an authentication service or generic proxy

Add browser HTTP/application adapters and writer-backed session records to IAM.
Keep `runtime/web` static. Reuse password policy, linked identity resolution,
TOTP verification/step consumption, account reads and epoch authority.

The browser receives an opaque reference only as `__Host-oodhive_session`, plus
safe user data. It receives no platform access JWT, refresh token or registration
capability. Browser session rows are a new transport/session kind under IAM's
authority, not a second account authority. Browser admission does not need to
mint or retain a platform JWT: it verifies the session row, key proof, current
account epoch and deadlines directly at IAM's writer.

The protected proof is exactly `GET /iam/api/browser/account`. After verified
admission it performs the existing `GetUserCommand` account read for the
server-selected principal, as `/api/me` does. It is not a React echo, header
impersonation mechanism, cross-service proxy or general cookie retrofit.

Envoy delegates only the contract's exact browser method/path pairs to this
IAM-owned guard. Those exceptions do not grant anonymous account access.
Unmatched API routes, including existing `/iam/api/me`, retain their existing
Bearer admission. There is no cookie-to-Bearer conversion in JavaScript.

### 2. Require fresh proof on every use, renewal and termination

Use the RFC 9449 DPoP proof-JWT format with a mandatory unpredictable server
nonce, ES256/P-256, method/URI checks and atomic replay rejection. This is an
explicit **cookie-session application profile**, not a claim that the existing
OAuth API implements RFC 9449 DPoP access-token transport. No `ath` is used:
the HttpOnly reference is not exposed as an OAuth access token. Instead, the
single-use nonce row binds the exact session/flow reference, immutable public
key, operation and method/URI. A proof for one reference cannot be substituted
for another. See the contract for the complete validation and transport rules.

Use browser WebCrypto and `dpop` **2.1.2** (`panva/dpop`, MIT, no runtime
dependencies in the published manifest) for proof construction. Rust JWS
verification uses the workspace's `jsonwebtoken` with its configured
`aws_lc_rs` backend (12.0.0 after synchronization with `master`). Pin the npm
version and use the library's ES256/JWK verification. Standard SHA-256 and
secure random generation use existing primitives.
JWT verification alone is insufficient: IAM also enforces nonce context,
deadlines, public-key equality and authoritative single consumption.

Generate a fresh non-extractable signing key for a new sign-in attempt; retain
the `CryptoKey` in same-origin IndexedDB for redirect/reload and valid-session
continuity. Persist no session reference or bearer in script-readable storage.
Keys are never rebound using a cookie, a public JWK or a challenge alone.
Lost keys require ordinary sign-in, not a weaker fallback.

Supported operation is capability-gated, not inferred from the user-agent.
Target current desktop Chromium/Edge, Firefox and Safari/WebKit. Qualification
must record actual browser versions and exercise key generation, IndexedDB
round-trip, signing after navigation and cross-browser refusal. WebKit automation
is not evidence that native Safari was tested. Unsupported/failed capability
checks stop sign-in with a usable explanation and no session.

This protects copied references without the signing capability. It does not
promise hardware attestation, protection against full browser-profile/OS
compromise, malicious same-origin script using the key, or live signed-request
relay. Non-extractability is defense in depth, not the proof oracle.

### 3. Finish factors before session issuance, on every producer

Separate authentication preparation from session finalization; do not call a
token-producing command and hide its result while MFA is pending.

For browser GitHub login, START binds the proof key and response mode into the
durable OAuth transaction. Reuse its configured callback URI and ADR-0412
transaction validation. The callback completes provider authentication once,
resolves only the linked account and records a bounded pending result. It
redirects to a constant Web completion route without credentials. A fresh
key-bound completion request either requires local TOTP or atomically finalizes
the browser session. Pending results cannot authorize protected reads.

The accepted provider-MFA evidence set for GitHub OAuth v1 is **empty**.
`two_factor_authentication`, provider enrollment, email verification, OAuth
success and a recent callback are not fresh sufficient-MFA evidence. Thus E5 is
conditional and is not triggered by this provider integration. E6 requires the
existing local code when local TOTP is enabled, and no code when it is off.
Adding a trusted evidence/freshness policy later requires an explicit contract
change; no speculative assurance framework is needed in this PR.

Reuse local TOTP algorithms, counters, enrollment and throttles, but add an
appropriate provider-factor issuance fence: the password-specific proof port
must not be passed a fabricated password or reused outside its authority.
Finalization rechecks the account, epoch, current factor state and applicable
password snapshot, then consumes the factor step and writes one session
atomically. Reset, factor activation, replay and concurrent finalization must
not bypass that fence.

The shared provider-login issuer must also fail closed for legacy JSON callers
when local TOTP is required and not satisfied. In this PR those legacy callbacks
return the existing error-envelope form with `403 totp_required`, no tokens and
no session; users can restart through the browser flow. This guard applies at
the shared issuer, not only to a GitHub HTTP handler. No additional provider UI
or legacy API MFA-continuation protocol is introduced.

Existing non-browser routes, fully authorized success DTOs, Bearer use, refresh
and OAuth transaction validation remain. Preserving an unconditional success for
a factor-required legacy callback is **not** compatible with E6. The intentional
refusal must be ratified with this ADR, documented and tested; it must not be
misreported as preserving every historical response outcome.

### 4. Use bounded server-owned lifecycle and revocation

Use a fresh 256-bit opaque cookie reference, a 12-hour absolute lifetime and a
30-minute sliding idle timeout. Renewal never extends the absolute deadline.
Only a successful authenticated operation or explicit bound renewal updates
activity; challenge requests and background polling do not.

Logout terminates the current browser session at the writer before clearing
the cookie/key. Every admission and renewal checks the current durable account
epoch and row termination state; no positive liveness cache or account-epoch
replica is introduced for these narrow routes. Recovery commits therefore
invalidate old browser sessions without relying on cookie deletion or UI state.
Already admitted work follows ADR-0316's admission ordering, not retroactive
cancellation. Other-session/device management and recovery UI are out of scope.

## Consequences

- One PR includes UI, IAM module/storage, exact edge/shell changes, tests and
  evidence. The module adds writer lookups and one nonce round trip per protected
  operation; this is proportionate for one account read, not a general API design.
- Proposed IAM migration identifier: `m20261205_000001_browser_sessions`, covering
  browser rows, bounded pending flows/challenges, and persisted browser delivery
  context for OAuth transactions. Recheck availability before registration.
- Nonces/replay consumption must work across replicas. Store only reference and
  nonce hashes; cleanup is bounded and supervised. Limits, cleanup and outage
  behavior are fixed in the contract.
- Cookie/CSRF/origin policy, sensitive-response cache controls and trusted return
  handling are part of admission, not optional frontend hardening.
- Deploy storage and guarded IAM routes before exposing UI/edge exceptions.
  Rollback disables the new entry points, never re-enables factor bypass.
- Browser qualification, deployed HTTPS/Envoy admission and independent security
  review are delivery gates. Static source inspection is not PASS evidence.

## Alternatives rejected

- **Same-origin Rust BFF in `runtime/web`:** sound if it delegates IAM authority,
  but unnecessarily makes the static server stateful and adds credential/renewal
  transport for one IAM account read.
- **Generic proxy or broad cookie support in ext-authz:** unnecessary shared
  surface and authorization risk for this slice. Revisit only when another
  protected application API is approved.
- **Cookie-only or second-cookie binding, IP/UA fingerprints, signed cookie
  contents:** copied cookies remain sufficient, or legitimate browser changes
  become authority. They do not meet E4.
- **DBSC-only:** browser/OS-specific deployment and documented standard-behavior
  fallback do not prove this lot's all-admissions guarantee.
- **WebAuthn on every request or browser client certificates:** changes interaction
  or provisioning beyond this approved password/GitHub journey.
- **Bearer SPA, exported signing keys, custom crypto:** violate the credential
  boundary or unnecessarily replace standard primitives.
- **Separate auth service:** duplicates IAM ownership and deployment/recovery work.

## Not decided here

Persistent-session preference UI, additional providers/evidence policies,
registration/linking, forgot-password UI, general authenticated navigation,
cross-service browser admission and full profile/device-theft resistance.
Timeout values are explicit engineering defaults, not a compliance claim.

## References

- ADR-0315 and [local TOTP contract](../contracts/iam-password-totp.md);
  ADR-0316 / [session liveness](../contracts/password-recovery-session-liveness.md);
  ADR-0400, ADR-0412 and ADR-0414 (the latter remains Proposed).
- `runtime/web/src/main.rs`, `ops/deploy/mesh/envoy.yaml`,
  `services/IAMRusty/http/src/{lib,platform_user,public_routes}.rs`,
  `services/IAMRusty/http/src/handlers/{auth,user}.rs`,
  `services/IAMRusty/application/src/usecase/oauth.rs`,
  `services/IAMRusty/domain/src/port/totp.rs`,
  `services/IAMRusty/infra/src/repository/totp.rs`.
- Existing regression sources: IAM `auth_totp`, `oauth_browser_transactions`,
  `auth_transactions_postgres`; static Web route tests. Not executed here.
- [RFC 9449 §§4, 8–9, 11](https://www.rfc-editor.org/rfc/rfc9449.html);
  [WebCrypto key serialization/security](https://w3c.github.io/webcrypto/);
  [DPoP library/API](https://github.com/panva/dpop);
  [published dpop 2.1.2 manifest](https://registry.npmjs.org/dpop/2.1.2);
  [Chrome DBSC](https://developer.chrome.com/docs/web-platform/device-bound-session-credentials).
- [GitHub authenticated user](https://docs.github.com/en/rest/users/users#get-the-authenticated-user);
  [GitHub OAuth scopes](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/scopes-for-oauth-apps).
- [OWASP ASVS 5.0 V3](https://github.com/OWASP/ASVS/blob/v5.0.0/5.0/en/0x12-V3-Web-Frontend-Security.md),
  [V7](https://github.com/OWASP/ASVS/blob/v5.0.0/5.0/en/0x16-V7-Session-Management.md);
  [NIST SP 800-63B-4 session management](https://pages.nist.gov/800-63-4/sp800-63b/session/).
  Consulted 2026-12-05; no conformance or live-browser claim.
- Wiki pointer: `obsidian/AI FOR ALL/projects/iamrusty/decisions/index.md`.
- Implementation evidence: none. Serena digest synchronization is pending because
  the required Serena MCP is unavailable in this architecture session.
