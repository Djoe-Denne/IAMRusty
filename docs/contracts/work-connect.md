# WorkConnect: enterprise authentication bridge

Proposed contract for [ADR 0419](../adr/0419-enterprise-sign-in-bridge.md).
The user requested a RustyCog service following the comparison in STORY-024.01.

## Trust and routing

One immutable connection binds one organization, a unique lowercase instance
slug, a protocol, an HTTPS issuer, a confidential client and an exact IAM
callback. Organization registration requires a second, exact
`test_redirect_uri` for connection verification. When configured, the
two callbacks must be the same IAM origin's `/iam/api/auth/{instance}/callback`
and `/iam/api/auth/{instance}/test-callback`. Explicit work signup additionally
requires `signup_redirect_uri` with the same origin and exact path
`/iam/api/auth/{instance}/signup-callback`. Login never initiates signup.
Authorization, cancellation and
error redirects preserve the selected URI. A code is redeemable only with
that URI. The test return is for IAM's administrator-bound verification
only, never for a session, link or grant. No wildcard or user-defined return
target is accepted. Never reuse an issuer or provider slug for a different authority.
Publish the whole validated catalogue or fail startup. Do not select upstream
addresses from browser input. Configure each issuer as a distinct OIDC
instance in OAuthConnect. Native enterprise OIDC uses that client directly.

### Active Directory

The AD profile uses verified LDAPS and a separate read-only
search identity for each connection. Keep that identity's credential in
operator-managed secret material, never in the browser catalogue. Restrict
searches to the configured scope. Require one enabled user and reject
partial, ambiguous, missing or malformed evidence. The supplied login is
either a UPN or a `sAMAccountName`, never a DN or a filter.

Microsoft documents [ordered bind name resolution](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/6a5891b8-928e-4b75-a4a5-0e3b77eaca52)
and [stable object identity](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties).
Authenticate the selected object and recheck its identity, enabled state
and scope after the bind. A successful bind or a mutable
[Who Am I name](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-adts/faf0b8c6-8c59-439f-ac62-dc4c078ed715)
alone is insufficient. Use a distinct AD subject namespace, with the
canonical non-nil `objectGUID` as stable identifier. Do not retry under
another name form, query another directory or import groups on failure.

The operator can select the [Samba AD profile](../adr/0424-samba-ad-qualification.md)
with an explicit `samba_domain`. Bind the reader and user by GUID DN.
Require `responseName = 1.3.6.1.4.1.4203.1.11.3` on the Who Am I response,
an exact `u:DOMAIN\account` value for the selected account and
the authenticated user SID at the start of Samba's RootDSE session token.
Check the second reader lookup against the original GUID, SID and account.
The SID's position is specific to Samba. An unordered set, group membership,
SID history and name-only proof are insufficient. Without that setting,
use a braced GUID and require a SID-valued Who Am I with no `responseName`.

The isolated Samba qualification must cover UPN and short login,
renaming and moving the same user inside the scope, deletion and recreation
with the old name, an out-of-scope move, disabled identity, loss of the
provider and credential rotation. Keep an independent LDAP control.
Scripted faults cover malformed evidence. Microsoft AD DS remains unverified.

### Browser boundary

The same RustyCog router serves standalone and embedded deployments under
`/work-connect`. Only the gateway exposes browser endpoints. WorkConnect
neither consumes nor issues platform sessions. A transient browser correlation
cookie has no authorization value. LDAP uses one short-lived HttpOnly
cookie per form. Its hidden selector is a digest of the random handle;
the selector alone cannot authorize or cancel a transaction. Completing
one form clears only its matching binding. A workload exchanges codes with its own
client authentication over TLS. Publish no role, membership or account events.

## Operations relative to `/work-connect/{instance}`

- `GET /.well-known/openid-configuration` and `GET /jwks` publish the exact
  issuer, supported endpoints and public verification keys.
- `GET /authorize` accepts only code flow, the registered client and callback,
  `openid`, state, nonce and S256 PKCE. Reject invalid requests locally: a parsed
  request rejected for the registered client and callback returns the OAuth error
  redirect carrying the exact received state, and an invalid client or callback is
  never redirected to. When several values are invalid at once,
  `unsupported_response_type` takes precedence over `invalid_scope`, which takes
  precedence over `invalid_request` for malformed state, nonce or PKCE values;
  the specification defines each code but no order for simultaneous failures. Store
  short-lived, browser-bound correlation before displaying a directory form
  or starting SP-initiated SAML. The browser never supplies the return target
  again. Cancellation returns `access_denied` and the original state.
- `POST /ldap` authenticates against the configured TLS directory. Require
  a nonempty password and a single stable directory ID. Credentials are
  transient. Do not log, persist, echo or forward them to IAM. Only the
  directory form uses `Referrer-Policy: strict-origin` so native submissions
  carry an exact `Origin` without the authorization query. Require a single
  matching origin for login and cancellation. Redirects and all other
  responses use `no-referrer`. The form posts credentials only to the local
  `ldap` route. Chromium also applies `form-action` to the subsequent 303
  navigation. The form's policy therefore names only `'self'` and the exact
  HTTPS callback accepted for this transaction. Never add a wildcard, an
  arbitrary request value, state or code. LDAP busy (51) and unavailable (52) during
  bind or search return HTTP 503 locally, not a user refusal.
- `POST /acs` accepts only a response to this connection's outstanding SAML
  request. The complete URL-encoded POST body, including `SAMLResponse`
  and `RelayState`, is limited to 512 KiB. Match that limit only on the
  registered connection's exact POST route at the gateway. Relay the
  digest of the random HttpOnly browser handle as the
  43-byte SAML `RelayState`. Require exactly one corresponding `SameSite=None`
  cookie and reject a missing or relabelled binding before consumption. Verify
  the request ID independently; the selector alone conveys no identity.
  Check trusted metadata, signature coverage, time, issuer,
  audience, recipient, correlation and replay before using a persistent ID.
- A successful upstream login returns an opaque single-use code and the
  original state to the registered callback. `POST /token` requires client
  authentication, the same redirect URI and the matching verifier. Consume
  the code atomically. Return a short-lived RS256 ID token with exact issuer,
  client audience, stable subject and nonce. No refresh token, platform
  scope, group, role, or automatic account assignment.
- Token errors contain only `error`. Follow [RFC 6749 §5.2](https://www.rfc-editor.org/rfc/rfc6749#section-5.2):
  return HTTP 401 `invalid_client` with a Basic challenge for failed client
  authentication; HTTP 400 `invalid_request` for malformed or incomplete
  requests or multiple credentials; `unsupported_grant_type` for other
  grants; and `invalid_grant` for a rejected code, callback or PKCE proof.
  Authenticate the client and check the callback before consumption. Check
  the supplied proof after consumption. For dependency failures, return
  HTTP 503 `temporarily_unavailable` rather than a grant rejection.

Use the [OIDC code flow](https://openid.net/specs/openid-connect-core-1_0.html#CodeFlowAuth)
and [RFC 9700](https://www.rfc-editor.org/rfc/rfc9700.html). Keep secrets
and private protocol payloads out of diagnostics. Bound inputs, concurrency,
storage lifetime and provider waits. Validation failures grant nothing.

Abandoning a SAML navigation can leave a pending attempt without a callback.
On the PostgreSQL writer, pending attempts live for 300 seconds and an
approved code for 60 seconds. Expiration denies redemption independently
of cleanup. Both serving roots run a five-second cleanup tick, including
while idle. Each tick removes at most 32 expired rows, skips locked rows
and retries writer failures on the next tick. A backlog can extend physical
retention. Live response and assertion reservations remain in force.

## Evidence required

Unit tests cover connection isolation, stable subjects, denial, expiry and
binding. Native Windows integration tests exercise real PostgreSQL, OpenLDAP
and SimpleSAMLphp with synthetic identities, signed responses and duplicate
consumption. Use real OpenFGA where evaluating permissions. Test with Dex
as an independent OIDC control. Keep simulated failures distinct from peer
interoperability. Document configuration, deployment, rotation and recovery.

**Backend k6 E2E: required** for the implemented E1 paths. Use Chromium
through the deployed gateway, IAM and OAuthConnect. Verify actual identity
and effective access after return, cancellation, refusal, rename and
equal names across organizations. The existing `auth-oauth-browser` scenario
alone does not demonstrate this. E2 is a design comparison; its performance
predictions remain unmeasured until a matched run exists.
