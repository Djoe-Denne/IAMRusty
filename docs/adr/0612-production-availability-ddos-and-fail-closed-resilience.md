# ADR 0612: Protect production availability against DDoS and fail-closed cascading outages with Edge Anycast scrubbing, PgBouncer SQL budgets, and HA fail-closed dependencies

- **Status:** Proposed
- **Reality:** Partial (application and mesh-layer availability controls are implemented in the repository: Envoy 16 KiB request body caps, 15 s request timeouts, 30 s stream idle timeouts, RE2 linear regexes, TLS 1.3, header normalization, `404` blocking of `/{iam,hive,manifesto,telegraph}/{internal,_internal}/` against honey-token P0 alert floods, distributed Redis `rate-admission` without global 1,024-IP local bucket lockouts, IAM Argon2id concurrency semaphores, and Manifesto escaped SQL `LIKE` / hardened `SECURITY DEFINER` owner listing. Cloud-edge Anycast scrubbing, hidden origin firewalling, adaptive JA4/ASN L7 edge filtering, CDN caching, per-service `PgBouncer` pooling, production PostgreSQL runtime timeouts, multi-AZ HA for Redis/PostgreSQL/OpenFGA/OpenBao, and Kubernetes `PodDisruptionBudget`/`HPA`/`ResourceQuota` manifests remain unimplemented production gates.)
- **Decision owner:** oodhive repository owner
- **Date:** 2026-12-28
- **Supersedes:** none
- **Superseded by:** none
- **Relation to existing ADRs:** Complements [ADR 0511](0511-production-fortress-defense-in-depth-hardening.md) (especially Pillar 6 L7 edge hardening and Pillar 4 `tenant-vault` transaction-local RLS), [ADR 0600](0600-cloud-portable-opentofu-k8s-gitops.md), [ADR 0601](0601-cluster-trust-namespaces-standalones.md), [ADR 0602](0602-observabilite-portable-otlp-lgtm.md), [ADR 0317](0317-bounded-replica-session-admission.md), [ADR 0319](0319-reserve-iam-session-fallback-capacity.md), and [ADR 0611](0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md). Does not modify the `Status` or `Reality` of any prior ADR.

## Context

oodhive enforces strict **fail-closed** security boundaries across authentication, authorization, rate admission, and tenant cryptography:

- When `ext-authz` / `browser-check`, Redis `rate-admission`, `OpenFGA`, `OpenBao`, or `PostgreSQL` is unreachable or saturated, affected endpoints deliberately return `503 Service Unavailable` rather than degrading to fail-open access.
- Application-layer defenses already mitigate a large class of asymmetric DoS vectors: Envoy enforces `request_timeout: 15s`, `stream_idle_timeout: 30s`, `max_request_bytes: 16384`, `headers_with_underscores_action: REJECT_REQUEST`, linear RE2 routing, and `404` blocking on all `/{svc}/_internal/` honey-token prefixes; `IAMRusty` protects Argon2id hashing behind local concurrency semaphores (`max_concurrent`) and distributed Redis IP/subnet/account admission without an in-memory 1,024-IP global lockout; and `Manifesto` escapes SQL `LIKE` wildcards (`\`, `%`, `_`) and avoids pre-RLS `SECURITY DEFINER` scans on targeted organization queries.

However, application and in-cluster mesh defenses alone cannot preserve availability against four production threat classes aimed at **taking the platform offline rather than exfiltrating data**:

1. **Volumetric L3/L4 DDoS (bandwidth / SYN / UDP amplification):** Any flood exceeding the cluster ingress NIC or uplink capacity saturates the network *before* packets ever reach Envoy or Rust services.
2. **Large distributed L7 botnets & HTTP/2 stream floods:** Tens of thousands of residential IPs can bypass per-IP/per-subnet limits, abuse HTTP/2 `RST_STREAM` floods (*Rapid Reset*), or hammer static/anonymous endpoints.
3. **Asymmetric SQL pool starvation & log-bombing:** Slow queries, leaked idle-in-transaction sessions, or a traffic burst in one service can exhaust shared `PostgreSQL` `max_connections` and starve critical authentication paths; high-volume `4xx`/`429` storms can fill shared node storage if logs are unbounded.
4. **Fail-closed dependency cascades & DNS outages:** Because oodhive refuses to fail open, degrading a single critical stateful dependency (Redis, PostgreSQL, OpenFGA, OpenBao) or authoritative DNS directly translates into platform unavailability.

## Decision

Adopt a **three-pillar production availability triptych** — **Edge Anycast Scrubbing**, **Per-Service `PgBouncer` & SQL Execution Budgets**, and **High Availability (HA) for Fail-Closed Dependencies** — while keeping every fail-closed security invariant strictly intact under load.

### 1. Edge Anycast Scrubbing, Hidden Origin, Adaptive L7 Filtering & Redundant DNS

1. **Upstream Anycast/BGP L3/L4 absorption:** Terminate public Internet ingress behind a dedicated Anycast DDoS scrubbing edge (e.g., Cloudflare, Fastly, AWS Shield, or equivalent sovereign EU/CH scrubbing provider) so volumetric L3/L4 floods are absorbed upstream of the cluster uplink.
2. **Hidden origin enforcement:** Cluster ingress load balancers and cloud firewall rules MUST drop all HTTP/HTTPS traffic not originating from the attested edge scrubbing IP ranges (or private interconnect/tunnel); the raw cluster IP MUST never be exposed in public DNS records or TLS certificates.
3. **Adaptive L7 botnet mitigation (JA4 / ASN):**
   - Enable TLS/HTTP client fingerprinting (`JA4`) and `ASN` reputation controls at the edge (aligned with Envoy's existing ingress stripping of `x-oodhive-client-ja4` and `x-oodhive-client-asn` so clients cannot spoof edge telemetry).
   - Trigger adaptive lightweight challenges (e.g., non-interactive proof-of-work / managed challenge) *only* under anomalous load on anonymous high-cost routes (`/iam/api/browser/challenge`, `/iam/api/browser/password`, `/iam/api/browser/signup`, `/iam/api/auth/password/reset-request`), preserving zero daily friction for normal authenticated users.
4. **Static CDN offload & Envoy HTTP/2–HTTP/3 stream hardening:**
   - Serve immutable hashed Web assets (`/assets/*`) from the edge CDN cache so anonymous asset floods never reach `runtime/web` or Envoy.
   - Configure explicit Envoy HTTP/2 stream caps (`max_concurrent_streams`), connection limits, and `RST_STREAM` flood protection (CVE-2023-44487 mitigation), keeping Envoy pinned to patched releases.
5. **Redundant Anycast DNS:** Host authoritative DNS on a multi-POP Anycast provider with DNSSEC enabled so DNS floods cannot make the platform unreachable.

### 2. Per-Service `PgBouncer` Pool Isolation, SQL Execution Budgets & Log Isolation

1. **Dedicated per-service `PgBouncer` pools in transaction pooling mode:**
   - Place `PgBouncer` (`pool_mode = transaction`) between application pods and `PostgreSQL` with independent connection caps per service (`iam`, `hive`, `manifesto`, `telegraph`, `lazaret`, `sentinel-sync`) and dedicated reserved capacity for IAM session-liveness fallback ([ADR 0319](0319-reserve-iam-session-fallback-capacity.md)).
   - **Strict compatibility invariant with `tenant-vault` RLS:** Transaction pooling is safe *because* `crates/tenant-vault` (`ScopedTenantTxn`, `ScopedUserTxn`, `set_rls_setting`) installs every RLS GUC strictly with `set_config('app.current_*', $1, true)` (`is_local = true`, transaction-scoped). Session-level `SET` / `set_config(..., false)` GUCs and prepared-statement cross-session assumptions MUST remain forbidden on `<svc>_app` runtime pools.
2. **Mandatory runtime SQL execution budgets:**
   - Configure role-level PostgreSQL defaults on every `<svc>_app` DML role (extending [ADR 0511](0511-production-fortress-defense-in-depth-hardening.md) Pillar 6): `statement_timeout = '3s'`, `idle_in_transaction_session_timeout = '5s'`, and `lock_timeout = '2s'`.
   - Separate read-replica pools from primary write pools so read surges cannot starve write commits or session revocations.
3. **Anti-log-bombing & storage isolation:**
   - Rate-limit / sample repetitive edge and `4xx`/`429` access/rejection logs so an L7 flood cannot exhaust log ingestion quotas or node disk space, and isolate telemetry/log storage volumes from stateful database PVCs.

### 3. High Availability (HA), Blast-Radius Isolation & Saturation Alerting for Fail-Closed Dependencies

1. **Never downgrade fail-closed security to fail-open under load:** Authentication (`ext-authz`, `browser-check`), rate admission (`Redis`), authorization (`OpenFGA`), and custody/key operations (`OpenBao`) MUST remain fail-closed (`503`). Availability is achieved through redundancy and isolation, never by disabling security gates.
2. **Multi-AZ HA topology for every fail-closed dependency:**
   - **Redis (`rate-admission` & invalidation Pub/Sub):** Multi-AZ HA deployment (Sentinel or Cluster with automatic failover), per-service ACLs (`ops/deploy/security/redis-acls.conf`), explicit `maxmemory` and safe eviction policies limited strictly to bounded rate-window keys.
   - **PostgreSQL:** Multi-AZ primary with synchronous/streaming standby failover plus verified read replicas ([ADR 0317](0317-bounded-replica-session-admission.md)).
   - **OpenBao:** Multi-node Raft HA cluster across availability zones with cloud KMS auto-unseal ([ADR 0511](0511-production-fortress-defense-in-depth-hardening.md) Pillar 7, [ADR 0611](0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md)) so pod restarts or node drains never seal the cluster.
   - **Stateless edge/auth planes (`envoy-mesh`, `ext-authz`, `browser-check`, `openfga`, core Rust services):** Minimum 2–3 replicas spread across availability zones (`topologySpreadConstraints`), protected by `PodDisruptionBudget` (`minAvailable`) and `HorizontalPodAutoscaler`.
3. **Kubernetes blast-radius isolation:**
   - Enforce namespace `ResourceQuota` and `LimitRange` plus `PriorityClass` tiers placing gateway/auth (`aiforall-gateway`, `iam`, `openfga`) above background workers and untrusted `aiforall-plugins` sandboxes so an attack on one workload cannot starve sibling pods of CPU or memory.
4. **Pre-exhaustion saturation alerting (OTLP / Prometheus, [ADR 0602](0602-observabilite-portable-otlp-lgtm.md)):**
   - Alert *before* fail-closed `503` thresholds trigger: `PgBouncer` active/waiting client ratio `> 75%`, Redis memory `> 75%`, `ext-authz` / `browser-check` p99 latency `> 200 ms`, `IAMRusty` Argon2 concurrency semaphore saturation `> 80%`, and `OpenBao` / `OpenFGA` error-rate spikes.

## Consequences

### Positive

- Closes the physical gap between strong application-level security and real-world network/infrastructure availability without introducing a single fail-open bypass.
- Isolates database connection budgets across bounded contexts while fitting naturally with `tenant-vault`'s transaction-local `set_config(..., true)` RLS design.
- Keeps routine authenticated user experience frictionless (adaptive challenges apply only to anonymous endpoints under attack; static assets are cached at the edge).

### Trade-offs & Operational Costs

- Adds upstream edge/Anycast and multi-AZ stateful HA infrastructure cost and Terraform/OpenTofu operational surface ([ADR 0600](0600-cloud-portable-opentofu-k8s-gitops.md)).
- Introduces an explicit edge TLS termination hop before Envoy (if using an L7 scrubbing proxy); therefore, sensitive credentials, verification tokens, and PII MUST never appear in URLs or query strings, and end-to-end encryption / customer-managed custody (`tenant-vault` / BYOK) remains responsible for payload confidentiality.
- Transaction pooling in `PgBouncer` requires continuous discipline against session-scoped PostgreSQL state (`SET` without `LOCAL`, advisory session locks, or cross-transaction temp tables) on runtime pools.

### Non-Goals

- This ADR does not select a single mandatory cloud vendor or scrubbing provider (vendor selection stays inside the portable OpenTofu environment adapters of [ADR 0600](0600-cloud-portable-opentofu-k8s-gitops.md)).
- This ADR does not mandate traffic-analysis padding or mixnet cover traffic (orthogonal metadata-privacy controls, evaluated separately from availability).

## Alternatives Considered

1. **Degrade Redis `rate-admission`, `ext-authz`, or `OpenFGA` to fail-open during overload:**
   - *Rejected.* Turns any volumetric or dependency-exhaustion attack into a direct authentication, brute-force, or authorization bypass, violating oodhive's core fail-closed security contract.
2. **Rely solely on in-cluster Envoy and Rust rate limiting without upstream Anycast scrubbing:**
   - *Rejected.* Physically ineffective against volumetric L3/L4 floods that saturate the cluster's upstream link before packets reach Envoy.
3. **Connect services directly to `PostgreSQL` without `PgBouncer` pool isolation:**
   - *Rejected.* A surge on a single non-critical read route can exhaust `PostgreSQL` `max_connections` and take down `IAMRusty` login, step-up verification, and session revocation globally.
4. **Use `PgBouncer` session pooling instead of transaction pooling:**
   - *Rejected.* Ties one server connection to each idle pod connection, defeating connection multiplexing under horizontal pod autoscaling (`HPA`) while bringing no benefit because `tenant-vault` already guarantees transaction-local `set_config(..., true)` scoping.
