# Organization sign-in connections

**Proposed, partially implemented.** [ADR-0421](../adr/0421-organization-connections.md),
STORY-024.02 E1–E3. These are expected outcomes, not qualification results.

**Evidence since S01.** [PR #142](https://github.com/Djoe-Denne/IAMRusty/pull/142)
extended the [deployed OpenLDAP journey](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576)
to explicit signup, separate account linking, two authorities, concurrent
MFA completion and connection lifecycle changes. The test organization
used uncached Hive decisions. This does not measure production cache expiry,
qualify Microsoft AD DS or establish E3 withdrawal of prior access.
The [later directory campaigns](enterprise-delivery.md#provisioning-and-access)
exercised effective withdrawal and recovery separately. See
[work sign-in](../functional/work-sign-in.md) for user-facing steps.

## E1 — Control one organization (01–08, 64)

**Trust.** Derive IAM, OAuthConnect, bridge and gateway registrations from one
operator-approved catalogue. Validate the entire catalogue before serving:
organization, non-reused connection and authority IDs, canonical unique provider
slug, protocol, upstream identity namespace, exact HTTPS issuer, client, callback
set and versioned trust material. Reject duplicates, reserved aliases, incomplete
entries and disagreement with durable authority history. A replacement authority
needs a new registration and explicit links. Never reuse a retired slug or
issuer for another authority. Configuration revision is not identity.

Keep the [boot and v2 rules](oauthconnect-multi-instances.md): no live client
reload, partial registry or browser-selected URL. A changed deployment requires
coordinated validation. Admit traffic only for matching registration fingerprints;
stale replicas fail closed. Stage candidates separately from the active material.
Direct OIDC bypasses WorkConnect. LDAP/SAML use the [bridge](work-connect.md).

**Directory profiles (owner decision, 2026-12-18).** The IAM catalogue
distinguishes `ldap` from `ad` in the immutable authority fingerprint.
Both require the same exact callback registration and admission checks.
Switching between them is not a configuration revision. The AD DS
registration binds one search scope and one dedicated read-only credential,
rotated by the operator. Names (`sAMAccountName` or UPN) select a directory
candidate only. Bind authentication to its immutable `objectGUID` and verify
the authenticated principal before issuing any result. Neither an unverified
lookup nor a matching email can establish the subject. On 2026-12-21 the
owner selected an [isolated Samba AD domain](../adr/0424-samba-ad-qualification.md)
for qualification, alongside an independent OpenLDAP authority. Microsoft
product certification is outside the acceptance scope.

**Administration.** Base `B = /hive/api/organizations/{organization_id}/work-connections`.
Every request requires [gateway session admission](browser-session-edge-admission.md)
and a fresh proof for the exact request. Hive checks the current organization
admin permission, including owner, on **organization_id**, not the nested UUID.
Check the organization block and reject stale cached allows. Membership alone
is insufficient. Check again on test finish, enable and receipt reads.

**S01 directory authority (owner decision, 2026-12-18).** Hive records the
absence of a managed directory only when it creates a new organization, in
the same writer transaction as the initial membership and outbox event.
Existing organizations have unknown status; do not backfill them from member
status or editable settings. For work administration require a fresh OpenFGA
allow and an active organization-scoped owner or administrator grant for the
same issuer and subject on the writer. Deny managed and unknown organizations
until authoritative block enforcement is available under STORY-031.01. A
sign-in connection is not a provisioning source. Future directory enrollment
must fence this local-only status before taking ownership.

Standalone deployment requires `work_administration_enabled` in Hive and
`work_administration_hive_san` in IAM. Hive uses the configured HTTPS IAM
origin, its TLS identity and workload credential. IAM checks the verified
client certificate against that exact DNS SAN in addition to the credential.
The monolith injects the equivalent in-process capability.

- `GET B` lists scoped registration choices and connections. `POST B` with
  `{registration_id,label}` creates an inactive connection and draft (`201`).
- For `C = B/{connection_id}`, `GET C` returns current policy, redacted revision
  history, test status, admission generation and ETag. Its `configuration_versions`
  lists currently approved version numbers for this registration, even after
  creation removes it from the list of unused choices. History is not an
  allowlist for new drafts. `POST C/revisions` with
  `{label,configuration_version}` appends a draft (`201`) within that authority.
  Never accept credentials, arbitrary endpoints, paths or account identifiers.
- `POST C/test {revision}` returns `202 {test_id,expires_at}`. The initiating
  administrator uses the IAM Test flow below. `POST C/tests/{test_id}/finish`
  credits only the same administrator's current, unexpired, successful round trip
  for that exact candidate and fingerprint. Return `200` with `verified` or
  `failed` and a safe reason. Pending, superseded or expired results cannot pass.
  Test never creates an account, link, session, membership or grant, and never
  changes the active configuration. It does not use a normal login as a probe.
- `POST C/enable {revision}` selects only the current verified candidate with
  matching deployed material. `POST C/suspend` stops admission; resuming requires
  a successful new test and enable. `POST C/revoke` is terminal. These return
  `200` with the committed policy. `POST C/rollback {revision}` copies a safe
  historical configuration into a **new draft** (`201`); test and enable again.

**Ordering and recovery.** Require an operation ID on each mutation and
`If-Match` on existing connections. Send one `Idempotency-Key` header
containing a non-nil UUID, and one strong `If-Match: "3"` style validator
using the returned decimal version. Serialize creation by organization and
registration. IAM compares the expected version, organization, actor scope,
transition and candidate in one writer transaction. Advance the ETag for every
committed change. A later draft or test supersedes prior candidate evidence,
not the active policy. Enable, suspend and revoke also advance a never-reused
admission generation. A failed operation cannot overwrite the winner.

Hive passes the verified `(issuer, subject)`, organization, operation ID,
expected version and typed input through a private, workload-authenticated TLS
port; the monolith injects an equivalent in-process capability. No forwarded
browser credentials or direct table access. In both deployments, register
typed commands in the Hive and IAM factories, compose ports in `setup` and
use `execute_once` for non-replayable work. Commit a redacted receipt with
the change. An authorized identical retry reads that receipt, never reruns
the test; changed input under the same ID conflicts. After an uncertain reply,
read `GET B/operations/{operation_id}` before starting any new operation.

Return `400` for malformed input, `401` for missing session, `403` for missing
authority, `404` for an absent or foreign resource after authorization, `409`
for stale versions, conflicts or illegal transitions, `503` for unavailable
authority or uncertain commit. Never report an uncertain change as successful.

## E2 — Select, return and associate (67–71)

### Approved S01 admission lifecycle

Hive verifies current organization administration authority before issuing or
revoking an organization sign-in reference. IAM owns the reference, stores
only its digest, and serializes revocation with admission on its writer.
`POST B/references` takes `{expires_at}` in Unix seconds. The idempotency
key identifies the reference. `POST B/references/{reference_id}/revoke`
uses that same key and an empty body. Neither operation changes a connection
version. An opaque `entry` may be used for `/login?entry=…` or, from an
established session, `/account/settings#work=…`.
Return the opaque reference only on initial issuance. An identical retry
acknowledges the prior issue without returning the secret or restoring a
revoked reference. The retry is scoped to the issuing organization and actor;
the reference ID is not a global selector. An administrator can issue a new
reference if the response was lost.
The reference selects the organization; it confers no identity or permissions.
IAM binds the resolved reference, connection and admission generation at
START. It rechecks them before recording the callback, on finalization and
after any required local MFA, in the transaction controlling the result or
session. If revocation or suspension commits first, the attempt cannot issue
a session. Renewing the reference or re-enabling the connection cannot
restore an invalidated attempt. An already issued session remains subject to
normal account and resource authorization.

This decision applies to the first LDAP sign-in slice. Its acceptance example
uses a pre-existing, explicitly linked account and the normal browser proof
and local MFA; authentication alone grants no resource access. It does not
ratify ADR 0421 as a whole or qualify enterprise signup, new account linking,
provisioning, SAML or native OIDC.

### Shared IAM provider links

On 2026-12-18 the owner chose to extend IAM's existing `provider_tokens`
model for explicitly confirmed work sign-in links. A work link references
the immutable organization connection and the verified provider subject.
It contains no access token, refresh token or token lifetime. It is an
identity link, never a delegated credential. A token lookup returns no
credential for this row. Ordinary OAuth credential writes must not replace
it, and session issuance rechecks the exact connection as well as the
provider, subject and linked account. Existing delegated OAuth rows retain
their credentials and have no work connection.

### Browser behavior

**Discovery.** `POST /iam/api/browser/enterprise/connections {entry}` resolves
an opaque, revocable organization-issued reference to its server-side scope.
Return `200` with only enabled, eligible connection IDs, labels and
`signup_available`. The latter requires a separately registered directory signup
callback. Discovery never authorizes an operation. Invalid,
expired or empty scopes return the same empty list. No global organization
search, email inference or membership grant. Require same-origin transport
and bounded requests. The reference is a selector, not authentication.

**Start.** Relative to `/iam/api/browser/enterprise`, POST `/start` or
`/signup/start` with `{entry,connection_id,return_to?}`, `/link/start` with
`{entry,connection_id}`, or `/test/start` with `{test_id}`. IAM re-resolves the
selection and current policy. Only Test may use a non-active candidate. Require
a fresh [browser proof](iam-browser-session.md) per operation: pending challenge
for Login/Signup; established session-challenge for Link/Test. Test must match
the authorized initiator. Bind the target principal at START, never on return.

Before returning `200 {authorization_url}`, persist the organization, authority,
registration fingerprint, revision and generation (or Test revision and ID),
intent, target if any, browser key/flow, normalized return path, exact callback,
expiry, signed state binding, browser nonce binding, separate authentication
nonce and S256 verifier. Use [IAM v2](iam-oauthconnect-v2.md) unchanged.

**Return.** Permit only exact registered GET `/iam/api/auth/<slug>/callback`
for Login or Link, `/signup-callback` for Signup and `/test-callback` for Test.
Use a closed set, one exact URI per flow, checked again at redemption. Keep existing
providers and their routes unchanged. No wildcard exemption, platform bearer,
Relink fallback or caller-selected intent. Strip incoming principal headers.
Consume a matching [writer transaction](../adr/0412-oauth-transaction-persistante-liee-navigateur.md)
once before exchange, including bound provider errors; mismatches never exchange.
Stage only the result and `303` to `/login/complete?method=work`,
`/account/settings?link=work`, `/signup/complete?method=work` or
`/work-connections/test/complete` respectively. No
credentials or provider details in the redirect. Test records only the outcome.

**Concurrency.** Support two simultaneous enterprise Login attempts, even on
the same connection. Give each a distinct key, transaction, short-lived
HttpOnly binding and non-authorizing tab selector. Bind the bridge form or
SAML request to its own attempt, not the most recent cookie for the slug.
No tab can complete or cancel another's attempt. The first successful session
commit for a shared browser login generation wins; competing finalization
returns `409 flow_unavailable` without replacing or clearing the winner.
Keep one pending Link per established session. Ordinary providers retain
their callback and proof formats.

The Web client serializes the initial Login challenge and provider Start
across same-origin tabs using Web Locks. This lets a cold browser receive
a shared HttpOnly generation cookie before another tab starts. Password
verification, provider redirects, finalization and MFA run independently.
Enterprise Login sends the public key thumbprint
as `X-Oodhive-Login-Key` on the signed Start and on both challenge and
operation requests for completion and MFA. The header selects a binding;
neither it nor the generation cookie is an authentication credential.
The callback uses the consumed transaction's flow hash. IAM arbitrates
session issuance in the writer transaction. Losing attempts must not
clear the winning cookie or discard the winning browser key.

Recheck the active authority and generation at consumption, result recording,
and in the transaction committing a link, signup, MFA or session. Never hold
writer locks across provider I/O. If suspension commits first, even an already
exchanged or MFA-pending attempt fails `409 flow_unavailable`; re-enabling or
rolling back cannot revive it. An earlier committed session is not revoked
by suspension. This stops platform admission, not an upstream page already open.

**Confirmation.** Apply [ADR-0413's enterprise exception](../adr/0413-oauthconnect-multi-instances-profils.md#enterprise-login-exception--2026-12-12).
Only an explicit link for the selected authority, exact issuer and verified
subject identifies the account. Missing or changed provider email never blocks
that lookup, changes addresses or selects another account. No link: offer
separate Signup or Link with a new START; no implicit account or transfer.

- Login uses signed `POST /iam/api/browser/complete`, then `202 mfa_required`
  and signed `/iam/api/browser/mfa` if enrolled. Recheck account epoch, link,
  platform identity and current factor evidence at commit. Only success returns
  `200 authenticated` and the bound session. Navigate to the stored allowlisted
  application path or `/`; the destination still checks access.
- POST `/signup/complete` or `/link/complete` under the enterprise base previews
  without account mutation. Only the matching `/confirm` commits. A signed
  `POST /signup/cancel` with `{}` discards the matching preparation without
  invoking the provider. Signed `POST
  /link/cancel` with the preview's `attempt_id` discards its preparation and
  returns `204`. A stale cancellation cannot invalidate a newer preview.
  Reuse the
  [signup and link rules](web-signup-account.md): fresh established-method
  authentication under ten minutes including required MFA for Link, existing
  verified address for guided linking, no replacement of methods or primary
  address. Import only an eligible secondary address. Signup without provider
  email requires an available user-entered address, initially unverified, and
  username. Commit signup, link and first session together. Return existing
  `409` guidance for conflicts without identifying the other account.

**Correlation is separate.** A sign-in link may exist without a directory
person. For [managed populations](enterprise-provisioning.md), require trusted
WorkConnect evidence binding the current organization, population, source,
epoch, person and directory revision to the verified authority and subject.
For LDAP, recompute the bridge subject from the canonical immutable `entryUUID`
in the approved directory namespace, organization and exact issuer. Without a
proven mapping report `Unresolved`; never join by email, DN, label or equal
strings across namespaces. IAM alone confirms the scoped person-to-principal
association with explicit consent and current account and provider proof.
Compare association revision and uniqueness atomically; one competing claim
wins. Reject stale evidence for access. Re-import cannot restore a revoked link.

## E3 — Enforce access independently (72)

Hive authorizes the [exact principal](authz-trust-domain-boundary.md). Neither
authentication, an association nor a successful test grants rights. Check the
authoritative organization block on the next protected action, including
existing sessions, alternate login and stale projections. A confirmed block
overrides manual and inherited grants; unknown block status fails closed.
Do not disable the personal account or unrelated organizations. Preserve the
block through relinking and source changes. Only newer authoritative active
evidence **and** explicit current administrator approval allow recomputation
under ADR-0420. Never restore saved privileges.

## Failure, cleanup and evidence

Bound cancellation/refusal returns the browser's safe `400` outcome; unavailable
dependencies fail closed (`503`, possibly locally at the bridge). No new
session or account change on refusal, cancellation or expiry. Retain the
bridge's exact LDAP origin, error and token rules. Audit transitions and
sign-in outcomes by opaque actor, scope, revision, correlation, time and safe
reason. No credentials, claims, codes, URLs, assertions or other-account data.
On terminal paths invalidate the attempt and discard transient material.
Bounded expiry cleanup must also work after abandonment or restart without
user credentials, reauthentication or provider calls. Preserve replay fences
through their rejection window, audit receipts, authority tombstones and blocks.

**Backend k6 E2E: required, E1–E3.** Agree the boundary and stage the hosted
peers first. Prove two organizations, admin versus member, failed candidate,
CAS race and cutover with PostgreSQL and real OpenFGA. Then exercise the
registered gateway/IAM/OAuthConnect/LDAP Chromium journey: explicit link,
MFA, two tabs, suspension, return, account read, one allowed and one denied
action, cancellation and outage. Review the rendered Web flow separately.
Keep STORY-024.01's deployed gate open through this integration. The pilot
is not IAM proof. E3 additionally needs STORY-031.01 enforcement: demonstrate
a previously granted principal blocked after alternate login while unrelated
access survives. A nonmember denial or queued withdrawal is insufficient.

**Backend test boundary.** Use the existing [k6 campaign](../../ops/tests/k6/ci/README.md)
and [scenario catalogue](../../ops/tests/k6/scenarios/catalog.json). For S01,
exercise the compiled Web application through the gateway with headless
Chromium via `k6/browser` and real provider redirects. The qualification shell
can prove backend protocol behavior only. Use `k6/http` for HTTP cases.
Verify backend responses, session state and effective authorization
with independent observations, sandbox, restoration and cleanup evidence.
Keep the bridge-only pilot separate from IAM acceptance.
