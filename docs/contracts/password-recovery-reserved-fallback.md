# Password recovery: reserved IAM session-liveness fallback

- Status: **Proposed / Unimplemented**
- Decision: [ADR 0319](../adr/0319-reserve-iam-session-fallback-capacity.md)
- Scope: the opt-in two-worker, one-authority disposable proof for STORY-003 v4 E3
- Comparison base: `0d0243f14eae96c81041d5e70541fd486c7c4bea`

This contract specifies proposed test oracles. It inherits the
[authoritative epoch and request contract](password-recovery-session-liveness.md#3-authoritative-liveness-interface)
and [bounded replica admission contract](password-recovery-replica-admission.md).
Reset commit immediately fences renewal; new admission with an old unexpired
platform token is refused at or after commit plus five seconds. Temporary
unavailability under contention is allowed; stale access or an admission
bypass is not. A healthy replica decision does not consume fallback capacity.

## Endpoint and transport

- With valid explicit opt-in, the private workload path is exactly
  `POST /iam/internal/auth/session-liveness/fallback`. In an IAM router
  mounted under `/iam`, the relative path is `/internal/auth/session-liveness/fallback`.
  Without opt-in the route is absent (`404` at IAM) and no reserved pool is
  constructed. Invalid opt-in must not produce a serving reserved lane or
  silently resolve to the legacy path.
- Require the dedicated `x-iam-session-fallback-token` workload capability.
  Missing, wrong, ambiguous duplicate, ordinary RPC, or checkpoint
  credentials cannot authenticate the reserved handler (`403` when reached).
  Public user bearers and claimed identity headers do not confer access.
  Authenticate before parsing the body or attempting admission; a request
  with a valid capability and a malformed body or epoch receives `400`.
  Neither class of rejection consumes a slot or attempts writer checkout.
- Reuse the incumbent bounded JSON request (1 KiB limit), canonical epoch
  parsing, response shape and `Cache-Control: no-store` on JSON decisions. For
  a valid platform query, use the same fenced primary: matching epoch, or
  absent epoch at epoch zero, is `200 live`; mismatch or missing account is
  `200 revoked`, with no `current_epoch` for a missing account. Preserve
  the incumbent handler's typed-error mapping (`Revoked` error to `401`,
  unavailable to `503`) and fail closed on `NotApplicable` for the platform
  issuer. Keep the issuer short-circuit: non-platform requests have no
  platform epoch lookup, and `not_applicable` can never be used as a mesh
  allow. For the opted-in worker, only a timely, well-formed, claim-consistent
  `200` is a decision; other replies, exhaustion, deadline expiry and
  transport failures are unavailable. Definitive denial stays `403` on mesh;
  unavailability is `503`. Neither forwards a principal or the request.
- Keep CA and hostname/SAN verification and workload client authentication
  on the private route; if a relay terminates TLS, verify the workload on its
  inbound side and the IAM peer on its authenticated outbound hop. Reuse a
  nonrecursive internal listener and an exact method/path allowlist, including
  a deny when the path is reached over any public listener or broader IAM
  prefix route. Prove no capability header is forwarded from public traffic.
  Reject wrong peers, alternate path forms at the routing boundary, and
  redirects. Both the worker and relay make at most one attempt, with no
  redirect, retry, or hedge.
- Audit which standalone, nested, ingress and private relay paths can reach
  each endpoint. Retaining a reachable legacy endpoint for authorized direct
  clients is compatible. It must not be usable by reserved workers as a
  second authority path: do not supply their old capability in this profile,
  exclude the legacy path from their relay allowlist, and verify that a
  reserved capability cannot call legacy or checkpoint routes. A reachable
  protected path outside the opt-in profile remains on its existing policy;
  it does not inherit aggregate qualification.

## Admission, ownership and time

- Share one admission budget among all reserved-route handlers in the
  authoritative IAM process, across both workers. Make a single admission
  decision before checkout against a concurrency ceiling and minimum
  monotonic spacing between admitted starts. Reject on either limit
  immediately with `503`; no wait queue, saved rate credits, or use of the
  ordinary writer pool. Rejected requests do not advance the next-start
  time or start writer work. Concurrency covers checkout, query, and any
  cancellation or protocol cleanup needed before slot reuse.
- Construct the reserved pool independently of the ordinary pool and bind it
  to the same fenced primary lineage. Never route this check to a
  subscriber, read replica, regressed writer, or alternate pool. The
  admitted-work ceiling cannot exceed the reserved pool's connection
  ceiling. Ordinary IAM operations, direct and legacy checks, and checkpoint
  writes keep their current pool wiring.
- Bound checkout and server response time inside the worker's existing
  upstream deadline, leaving transport and delivery margin. Apply a
  database-side statement deadline to each reserved epoch read, including
  lock waits; bound the total operation rather than renewing its budget on
  each step. Return `503` if a timely authoritative result cannot be delivered.
  An expired request can never later produce an allow.
- An HTTP timeout or disconnect does not by itself prove a dispatched
  statement stopped. Keep the permit with the owned operation through
  completion or acknowledged cancellation and connection cleanup. If reuse is
  unsafe, discard the connection; do not count the slot reusable while
  prior work can still execute. Bound and verify the drain on recoverable
  failure; if completion cannot be established, keep the lane fail-closed
  rather than exceeding configured capacity.
- IAM does not coalesce reserved requests in this proof. Existing worker
  coalescing may join only identical in-flight `(issuer, subject, auth_epoch)`
  queries, within the same freshness budget. Sharing a completed decision,
  joining across workers or epochs, or adding any optional retries is
  outside the proposal. Use distinct principals in capacity witnesses.

## Evidence required

1. **Admission:** two caller groups on one authority; same-budget contention,
   separate rate and concurrency refusals, timely positive controls,
   zero writer entry on refusals, and proof that capacity returns after
   completion or bounded cancellation. A `503` alone is ambiguous.
2. **Pool isolation:** hold the reserved lane and complete an ordinary
   DB-backed operation; hold ordinary checkouts and complete a reserved
   lookup. Independently attribute both to their intended pools on the same
   writer. Witness database-side timeout and post-disconnect drain with
   actual PostgreSQL activity; a fake checker or an HTTP timeout alone is
   insufficient.
3. **Trust and compatibility:** default route absence, authorized private
   success, unauthorized rejection before checkout, and no public
   forwarding or legacy escape. Keep existing direct, legacy, optional-auth
   and healthy replica decisions as positive and negative controls.
4. **Disposable integration:** identify two distinct active Check workers and
   one authoritative IAM process, and independently count actual attempts,
   IAM admissions/refusals, active reserved work and downstream calls. Show
   both limits bind at IAM while ordinary DB-backed IAM still succeeds.
   Witness reachable stalled apply, a real reset commit, immediate old
   renewal refusal, cutoff on each worker with an unexpired old token,
   fail-closed unavailability without forwarding, and recovery to fresh
   replica-only decisions on both workers. Preserve the late-positive
   delivery control. A run shed entirely before IAM is inconclusive for
   aggregate saturation.

Predeclare the topology, limits, ordinary IAM control envelope, time bounds
and evidence custody for each attempt. Connection isolation is not compute
or storage isolation. Additional serving IAM processes or worker surge,
other deployments and untested reachable paths require separate accounting
and qualification before activation. No default or rollout change is part
of this proposal.
