# Browser session admission through the mesh

- Status: **Proposed / Partial**; owner constraints confirmed on 2026-12-06.
  See the [implemented browser recovery path and evidence](../missions/20261212-story-003-recovery.md).
- Authority: [ADR 0415](../adr/0415-iam-browser-session-proof-binding.md).
- Reuses [ADR 0317](../adr/0317-bounded-replica-session-admission.md) and its
  [replica proof and fallback contract](password-recovery-replica-admission.md).
- Historical baseline: `492472905528dca082f07d325ea6a3ab0bbef98e` admitted browser
  reads through the IAM writer and issued platform user access JWTs. See the
  [retirement contract](platform-user-auth-retirement.md) for the current boundary.

## Public and internal channels

IAM owns credential and factor checks, issuance, renewal and termination.
Envoy delegates ordinary protected admission to `ext-authz`. A normal
request uses the verified subscriber and the replay ledger without calling
IAM for admission or touching its writer. An IAM resource handler can still
perform its own business read. Other resource handlers keep their existing
authorization rules.

- Exact browser password, GitHub START, callback, completion, MFA and pending
  `POST /iam/api/browser/challenge` routes remain IAM operations. Pending
  flows and registration continuations cannot grant protected access.
- `POST /iam/api/browser/session-challenge` is an exact gateway route to the
  worker. It accepts `{operation}` for established `account`, `renew`, `logout`,
  `authenticator` or `step_up` and returns `{nonce,key_id,server_time,expires_in}`.
  Preserve same-origin, bounded-body and transport checks. It is not a session write.
- `GET /iam/api/browser/account` is admitted by Check through the mesh and
  runs the real `GetUserCommand` for the resulting principal. The initial
  account route has no query or alias. No per-read writer fence or idle touch
  runs on this path.
- For a protected resource request, the challenge operation is `request`.
  Send the exact uppercase `method` and the origin-relative `target`
  (including its query). The worker binds the envelope to the same method
  and target seen on Check, under the configured HTTPS origin. Only the
  service API namespaces in IAM, Hive, Manifesto and Telegraph qualify;
  browser lifecycle and private worker paths have their own treatment.
  Resource authorization stays with the destination handler.
- Exact `POST /iam/api/browser/renew` and `/logout` go to IAM's authoritative
  proof-bound handlers. IAM consumes those operation proofs, not Check.
- Check uses a private, workload-authenticated fallback with a dedicated
  capability. It does not go through public admission.

Keep the configured HTTPS and gateway mTLS boundaries. `EXT_AUTHZ_PLATFORM_ISSUER`
is mandatory and fail-closed on worker startup, and the worker never reads or merges
authentication headers from Check request JSON bodies. Envoy strips
incoming principal headers; only Check can supply the verified `(iss, sub)`
and `x-principal-step-up-verified-at` on the trusted gateway-to-service hop. Canonical proof targets use the
configured public origin and the actual matched request, not forwarded
authority supplied by the caller. Forward only bounded admission inputs.
A rejected or indeterminate session credential does not become an anonymous
request, including on optional-auth routes. Reject ambiguous combinations
of session and Bearer credentials. Direct and embedded routers must not
become alternate unverified platform-human ingress.

## Admission state and freshness

Use one ordered logical publication/subscription for
`iam_session_liveness_epochs`, `iam_session_liveness_checkpoints`, and a
dedicated `iam_browser_session_admission` relation. The new relation contains
only the reference digest, issuer, account UUID, session epoch, immutable
public JWK, absolute and idle deadlines, `step_up_verified_at` and termination
flag. The verifier derives the key thumbprint from the canonical JWK. Only
authenticated session rows are projected. Pending state, password snapshots,
credentials, cookie values and private keys never enter the projection.

Issuance, renewal, termination and removal update the projection in the same
transaction as source state. Reset advances the account epoch; it need not
rewrite session rows. Read the session, epoch, applied checkpoint and
readiness generation in the same subscriber snapshot. Readiness covers all
three relations. Apply the existing three-second proof age, one-second Check
delivery and safety headroom, with a five-second maximum from the reset
commit. Recheck proof freshness, lineage and deadlines before allowing.
Do not cache a positive result across requests.

Definitive revocation or expiration is a denial. If the replica cannot
decide reliably, use the existing bounded IAM fallback budget with an
authoritative session-state read by digest. The worker verifies each
request's proof and performs replay consumption. No valid decision in time
means refusal. IAM fallback cannot substitute for unavailable replay storage.

## Browser proof and lifecycle

Keep the existing browser-signed ES256 proof and cookie reference. An
established-session challenge is a short-lived authenticated envelope, not
an IAM challenge row. Bind it to the session digest, epoch, key thumbprint,
operation, method and canonical target, include unpredictable data and a
key generation, and cap its lifetime at 60 seconds. Use a standard MAC
implementation; a holder of only the cookie must not be able to consume
the legitimate signer's challenge capacity.

After checking the envelope and browser signature, atomically consume
the nonce digest in a shared PostgreSQL replay ledger outside the IAM
writer and outside the replicated relations. All Check workers and IAM
lifecycle handlers share that ledger. Its writable credentials are distinct
from subscriber read access. Only a confirmed committed consumption permits
continuation. Reuse never admits; ambiguous commit, unavailable ledger or
untrusted ledger history fails closed. Keep entries until acceptance is
impossible. Invalidate the affected challenge generation before serving
after an unverified ledger restore. An operation still consumes its proof
if later work fails.

Bootstrap the ledger on the subscriber cluster, in an isolated
`iam_browser_replay` schema. The separately provisioned runtime login
`iam_session_replay` can call
`iam_browser_replay.consume(bytea, bytea, timestamptz)` but cannot read or
edit its table directly. The arguments are the two SHA-256 digests and the
verified challenge expiration. A successful insert returns `true`; a
duplicate, invalid digest or deadline returns `false`. The database also
rejects an expiry outside its current 60-second acceptance window. A
trusted maintenance operation, separate from runtime admission, removes
only entries that can no longer be valid. Deploy with a bounded clock
uncertainty policy; invalidate challenge generation on a clock discontinuity
that invalidates those bounds.

Retain the 12-hour absolute and 30-minute idle defaults. Ordinary reads
do not write activity; only explicit, activity-driven renewal extends the
idle deadline. Reset immediately stops renewal and stops new admissions by
five seconds after commit. A logout terminates at the writer; acknowledge
success only after the serving admission horizon has elapsed or an equivalent
barrier proves old views cannot admit. Give logout a separate bounded response
deadline. An uncertain result does not clear the browser signing key.
Before the absolute session deadline, a signer can request a new logout
challenge and repeat confirmation if a response was lost. This operation
may use the terminated session's immutable key and original epoch solely
to confirm its own termination. Account reads and renewal still require an
unexpired, unterminated session at the current account epoch. A consumed
proof is never reused to repeat logout.

## Browser-only platform user access

[ADR-0417](../adr/0417-browser-only-platform-user-access.md) defines the product
boundary. IAM's browser-serving configuration excludes legacy JSON credential
issuance and refresh. Check refuses platform access JWTs on the browser edge.
The [retirement contract](platform-user-auth-retirement.md) also removes
the former compatibility profile from isolated fixtures.
Preserve organization and external issuer trust, workload credentials,
provider artifacts, purpose-limited registration continuations, and
issuer-qualified resource authorization. A pending registration result
does not establish an authenticated session.

Qualify a real protected request with a verified subscriber and replay ledger
while request-triggered IAM
admission is unavailable. Also prove rejection when freshness cannot be
established, fallback behaviour within budget, the reset cutoffs, confirmed
logout ordering, single consumption across workers, and continued admission
of preserved identity channels within their existing permissions.
Use synthetic accounts and the delivered HTTPS route. Test the projection
separately: pending rows are absent, source lifecycle changes commit with
the projection, and a rollback cannot leave a projected session.
