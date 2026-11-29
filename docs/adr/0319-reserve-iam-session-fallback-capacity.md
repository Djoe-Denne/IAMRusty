# ADR-0319 — Reserve IAM connection capacity for session-liveness fallback

- Status: **Proposed**
- Reality: **Unimplemented**
- Date: 2026-11-29
- Scope: STORY-003 v4 E3, aggregate fallback qualification
- Builds on [ADR 0316](0316-password-recovery-session-liveness.md) and
  [ADR 0317](0317-bounded-replica-session-admission.md)
- Contract: [Reserved IAM session-liveness fallback](../contracts/password-recovery-reserved-fallback.md)

## Context

ADR 0317 requires bounded authoritative fallback and a separate IAM capacity
reservation before rollout. Each Check worker permits eight distinct outstanding
calls, at most 128 waiting callers, and one new dispatch per 25 ms, within a
600 ms upstream budget. Adding workers multiplies those local limits. The
current IAM HTTP liveness handler uses the ordinary primary writer pool,
also used by IAM account operations. The
[historical hosted witness](../missions/20261128-password-recovery-replica-qualification.md#capacity-qualification-boundary)
used one worker and sequential fallback; it did not qualify concurrent fallback
or reserve connections for ordinary IAM work.

## Proposed decision

For the first disposable proof, point two real Check workers at one
authoritative IAM process. Opt in to an exact workload-only
`POST /iam/internal/auth/session-liveness/fallback` with a capability separate
from the ordinary internal and checkpoint credentials. Keep the existing
transport trust: verified HTTPS, authenticated workload peers, exact routing
and no public ingress to the reserved endpoint. The existing legacy endpoint
is retained for its current consumers; an opted-in worker cannot use it as
overflow or recovery.

Construct one process-wide fail-fast admission budget and one separately
bounded connection pool to the same fenced writer. Admit before checkout;
bound concurrency, start rate, and database execution. Count admitted work
until it actually completes or cancellation is resolved, even after the HTTP
waiter leaves. Use the existing authoritative epoch rules and fail closed when
neither admission source supplies a timely decision. Leave current direct IAM,
direct companions, checkpoint writes, healthy replica admission, and reset and
renewal rules intact.

Connection slots are the reserved resource. The pools share database CPU, I/O,
locks, and failure domains. Account for all clients and deployment overlap
against the writer's connection limit, and measure ordinary IAM independently
under real contention. Pilot limits are experimental configuration, not product
limits or throughput promises.

## Alternatives

- **Worker limits or a relay circuit breaker only:** bound part of the
  offered traffic while leaving checkout capacity shared with ordinary IAM.
- **Put the existing internal route behind the reserved limit:** couples
  direct companion clients to mesh fallback and changes their overload
  behavior.
- **Separate pool only:** reserves connection slots but does not establish
  fail-fast shared admission, rate control, or how much timed-out work remains.
- **Distributed limiter:** unnecessary for the initial single-authority
  topology. Multiple serving IAM processes, including overlapping replacement
  processes, would require a new aggregate envelope and proof.

## Qualification and rollout

The disposable two-worker result must show both shared limits, continued
independent IAM work, fail-closed saturation, the existing five-second maximum
from reset commit, and return to the replica path after catch-up. Proof of those
outcomes still applies only to the tested topology, traffic envelope and
revision. Changing defaults, enrolling deployments, scaling the authority or
activating mesh remains a separate decision. This proposal supplies no such
authorization and does not revise ADR 0316, ADR 0317, or E3's product wording.
