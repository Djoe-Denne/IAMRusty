# ADR 0323 — Share admission budgets across replicas while preserving principal authority

- Status: **Proposed**
- Implementation: **Partial**; application changes require qualification and deployment.
- Date: 2026-12-21
- Scope: STORY-040 E1, STORY-040.01 E2
- Supersedes: none. [ADR 0511](0511-production-fortress-defense-in-depth-hardening.md)
  remains Proposed.

## Context

IAM's local semaphore bounds concurrent authentication work. Its in-memory
address and account counters restart independently on each replica. Charging
an authenticated password change or factor enrollment to the transport peer
also spends the budget of unrelated colleagues behind that peer. The shared
gateway knows the verified principal, while only a resource service can
establish which organization owns a resource.

## Proposal

Require one shared Redis authority per environment. All replicas of each
service use the same policy, service identity, database and digest key.
Use verified TLS with mounted trust anchors, a separate named ACL per
service and service-scoped HMAC-SHA-256 keys. Keep Redis credentials and the
digest key separate. Never send account names, addresses, principal strings,
browser references or request paths to Redis. Use distinct key domains for
each dimension. Retain the explicit isolated-test boundary in IAM.

- Resolve anonymous sources from the accepted transport peer. Only the
  configured certificate-verified gateway or a matching proxy network and
  SAN can supply an appended downstream peer. Preserve the bounded,
  single-header XFF parser. Normalize IPv4-mapped addresses. Charge the
  address and its IPv4 /24 or IPv6 /64 together. Pending challenges and
  discovery use a separate pair of limits. A pending factor flow remains
  pending even when an established cookie is also present.
- For password and signup, consume the existing possession proof, then
  reserve local capacity and atomically admit address, network and
  normalized identifier before account lookup, registration or password
  verification. Recovery and browser sign-in share identifier counters.
  Keep the permit through the work and writer fence. Preserve writer
  mismatch, reset issuance, factor, replay and revocation rules.
- Use a separate challenge budget keyed by a digest of the opaque session
  reference for established-session challenges. Challenge issuance confers
  no principal authority. Check verifies the bound proof, consumes its
  nonce, validates liveness and then charges the exact `(issuer, subject)`.
  Organization bearer admission charges this pair only after verification
  and exclusion of platform bearers. Recheck freshness after waiting for
  Redis. Emit upstream identity headers only on success.
- Share one read budget for GET/HEAD and one write budget for other
  admitted operations. The existing stricter IAM account cap for password
  changes and TOTP enrollment applies independently after platform
  extraction. Preserve local capacity controls without an address debit
  for those mutations.
- A resource service charges the owning organization after resolving
  ownership and authorizing the principal, before resource work. Check
  cannot determine this scope from a JWT claim, header, URL or request
  body. The service and Check make separate decisions: downstream refusal
  does not refund an admitted Check or make a consumed proof reusable.

Each decision runs a single fixed-size Lua script with at most three keys
in the same Redis hash slot. Check every count and remaining TTL before
writing any key. Start the fixed window at the first successful debit and
retain its expiry on subsequent increments. An exhausted dimension denies
the whole batch. A malformed reply, missing expiry, permission error,
timeout or lost connection cannot grant work. Redis may have applied a
debit when the response was lost; never replay an ambiguous write. Script
execution excludes concurrent commands but does not roll back runtime
errors. Require a dedicated capacity budget and `noeviction` to prevent
silent loss of active counters.

Return **429** with a positive `Retry-After` bounded to 60 seconds for
exhaustion. Return **503** for an unavailable required budget. Preserve
existing denial semantics for invalid credentials. A retry of a protected
operation requires a fresh proof. No fallback to a local allow decision
is permitted when the shared authority fails.

## Consequences and qualification

The service client multiplexes requests, caps concurrent Redis operations
and uses a 250 ms total Redis deadline inside Check's existing one-second
budget. The additional round trip, availability dependency, single-slot
capacity and clock-independent expiry need measurement. A restart, stale
failover, key rotation or inconsistent deployment can reset counters.
Coordinate key and policy changes across all replicas and qualify the
Redis topology before rollout. Per-instance limits alone multiply usable
capacity by the number of replicas. Spending unreserved tokens from a
local cache would weaken the shared limit.

Verify real TLS and ACL enforcement, concurrent multi-replica decisions,
expiry, outages, recovery and no entry to expensive work after denial.
Exercise two distinct bound sessions behind one peer in an isolated
campaign with deliberately small limits. Independently qualify service
ownership, public invitation preview, Envoy denial headers and latency.
These deployment and evidence gates remain open.

## References

- [Identity](0305-account-identity-trust-domain.md),
  [gateway trust](0308-mesh-authn-jwt.md),
  [principal authority](0314-principal-authority-through-openfga.md),
  [bounded session admission](0317-bounded-replica-session-admission.md),
  [browser-only access](0417-browser-only-platform-user-access.md).
- [Browser admission](../contracts/browser-session-edge-admission.md),
  [password verifier](../contracts/password-verifier.md) and
  [TOTP](../contracts/iam-password-totp.md).
- [Counter policy](../../crates/rate-admission/src/lib.rs),
  [atomic decision](../../crates/rate-admission/src/admit.lua),
  [IAM boundary](../../services/IAMRusty/http/src/rate_limit.rs) and
  [Check](../../workers/ext-authz/src/check.rs).
