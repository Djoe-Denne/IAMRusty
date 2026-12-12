# Current test scope and deferred qualification

**Working decision — 2026-11-29.** Revisit when a delivery or rollout needs
additional evidence. This is the current test scope, not a permanent rule.

- Use infrastructure in functional tests when it is needed to verify that
  components communicate correctly: for example, whether a request reaches
  the intended service, whether a fallback works, or whether an unavailable
  dependency causes a safe refusal. Exercise the smallest existing path
  that can establish the result.
- Defer local Kind qualification and CI end-to-end campaigns for the current
  delivery. Keep existing evidence and workflows as they are.
- Performance, stress, and capacity testing are separate work and are not
  scheduled now. Functional runs do not establish CPU or memory capacity,
  sustainable throughput, or availability under saturation. Define the
  workload and pass criteria separately when that evidence is needed.

## STORY-003 E3 — Browser admission and fallback capacity

The historical `STORY-003.03` closure covers the access-JWT path.
[ADR-0418](../adr/0418-retire-platform-user-bearer-authentication.md) retires
that path. The current [browser qualification contract](../contracts/platform-user-auth-retirement.md)
requires a separate functional witness under stalled replication. The
[browser proof and evidence](../missions/20261212-story-003-recovery.md)
explain the bound and the deployed two-session experiment. Shared fallback
capacity under saturation remains separate from that functional proof.

The [single-worker qualification](../missions/20261128-password-recovery-replica-qualification.md)
observed the five-second cutoff on the tested paths. Its delayed-positive
control returned `503` without forwarding to the protected service. The
[subsequent hosted run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46283878558)
also verified fallback on loss of the worker's PostgreSQL reader connection
and recovery to replica-only admission on the historical route.

The [reserved fallback path](../adr/0319-reserve-iam-session-fallback-capacity.md)
is off by default. The hosted browser case exercises the writer lookup
with stalled replication. Aggregate load from two workers sharing one IAM
process remains unqualified. Saturation may cause
temporary unavailability when a fresh decision cannot be obtained; this is
an acceptable failure mode, provided the protected request is not forwarded.
There is no observed unauthorized admission from saturation. The
[five-second requirement](../contracts/password-recovery-replica-admission.md)
still applies, and the existing results do not certify untested paths or
topologies.

Revisit before enabling the reserved path or rolling out a multi-worker
topology that depends on it. Qualify capacity separately: verify the shared
fallback limits and measure whether ordinary IAM operations can still
complete at the intended load. If a new path can deliver a stale positive
decision, check that boundary with a targeted delay and verify that no new
protected request is admitted after the cutoff.
