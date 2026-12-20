---
id: STORY-040
title: >-
  Protect legitimate team traffic under abuse while isolating tenant data and
  untrusted plugins
status: Accepted intent
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-20T19:45:09Z'
labels:
  - security
  - business
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0010-gate-preprod-workload-certificate-ca.md
  - docs/adr/0012-apparatus-http-knative-par-binding.md
  - docs/adr/0510-web-e2e-coverage-and-contract-proof.md
priority: high
ordinal: 79000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As a platform operator or enterprise team member, I want abusive traffic, compromised queries, lateral pod movement, and untrusted third-party plugins contained by hard cryptographic, SQL, network, and kernel boundaries without throttling colleagues who share a corporate or campus network.

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Related: [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md), [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md), [STORY-036](story-036%20-%20Investigate-IAM-sign-in-and-authenticated-request-performance.md)
- Technical work: [STORY-040.01](story-040.01%20-%20Enforce-Envoy-L7-protocol-guards-NAT-safe-principal-rate-budgets-closed-Serde-DTOs-and-SQL-timeouts.md), [STORY-040.02](story-040.02%20-%20Replace-static-S2S-tokens-with-short-lived-X.509-mTLS-peer-SAN-allowlists-in-rustycog-http.md), [STORY-040.03](story-040.03%20-%20Add-zeroized-in-memory-DEK-envelope-caching-and-PostgreSQL-NOBYPASSRLS-tenant-isolation.md), [STORY-040.04](story-040.04%20-%20Harden-supply-chain-with-distroless-images-cosign-admission-internal-bus-TLS-ACLs-and-Tetragon-eBPF.md), [STORY-040.05](story-040.05%20-%20Attest-Lazaret-workload-enrollment-block-DNS-rebinding-egress-and-isolate-plugins-in-Kata-or-gVisor.md)

References: [ADR 0511 — Fortress Hardening](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) · [ADR 0010 — Workload CA Gate](../../../../../../docs/adr/0010-gate-preprod-workload-certificate-ca.md) · [ADR 0012 — Knative Per-Binding Runtime](../../../../../../docs/adr/0012-apparatus-http-knative-par-binding.md) · [ADR 0510 — Web-Backend Contract Proof](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)

## Research, Security Rationale & Performance/QoL Guardrails

- **QoL guardrail (NAT-safe rate budgets):** Source-IP / subnet (`/24` IPv4, `/64` IPv6) rate limits apply strictly to unauthenticated endpoints (`/auth/*`, recovery) so 50-200 coworkers behind one corporate NAT gateway never lock each other out; authenticated traffic budgets key on `(principal_iss, principal_sub)` and `organization_id`.
- **Performance guardrails:**
  - **S2S mTLS SAN check (`< 1 µs`):** Verified once per persistent HTTP/2 TLS 1.3 handshake (`~1 ms`), zero-copy peer SAN read per request in `rustycog-http`.
  - **Zeroized in-memory DEK cache (`TTL <= 60 s`, `~5 µs` AES-NI):** Eliminates `+2-4 ms` synchronous `OpenBao` Transit RPCs per row while evicting immediately on KMS withdrawal.
  - **Scalar-only PostgreSQL RLS (`< 0.1 ms`):** `DML-only` `NOBYPASSRLS` roles with leading `organization_id` composite indexes and zero SQL subqueries inside policies.
  - **Isolated P4 sandbox cost (`0.00 ms` core SaaS):** `Kata Containers` / `gVisor` overhead (`+35-90 MiB` RAM, `~300-600 ms` cold wake-up from Knative zero replicas) applies exclusively to `aiforall-plugins` pods, paired with a non-blocking *"Waking module..."* Web indicator.
- **Backend k6 E2E:** `required` (`E1-E5`).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Credential-stuffing, oversized JSON payloads, malformed headers, and unknown DTO fields are rejected at the edge without throttling multiple authenticated colleagues sharing the same corporate or campus NAT IP.
- [ ] #2 E2 - Every internal service-to-service call and gateway principal header is authenticated by short-lived workload X.509 peer SANs; static shared S2S header secrets are retired and spoofed pod-to-pod principal headers fail closed with 403.
- [ ] #3 E3 - Runtime database connections operate with DML-only NOBYPASSRLS credentials and per-organization AEAD / Row-Level Security bulkheads so a missing application filter cannot read or mutate another organization's rows.
- [ ] #4 E4 - Untrusted Apparatus P4 plugins cannot enroll in Lazaret without attested Kubernetes identity, cannot reach internal or cloud-metadata IPs via DNS rebinding, and run inside dedicated kernel-isolated sandboxes with clear UI feedback on cold wake-up.
- [ ] #5 E5 - Production containers run shell-free and read-only from cosign-verified digests over TLS-authenticated internal buses, with automated KMS unseal and eBPF quarantine on unexpected child-process execution or unauthorized egress.
<!-- AC:END -->
