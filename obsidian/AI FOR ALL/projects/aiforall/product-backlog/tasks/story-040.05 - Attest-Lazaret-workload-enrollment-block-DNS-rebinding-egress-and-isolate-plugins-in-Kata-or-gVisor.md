---
id: STORY-040.05
title: >-
  Attest Lazaret workload enrollment, block DNS-rebinding egress, and isolate
  plugins in Kata or gVisor
status: Done
assignee: []
created_date: '2026-12-20T19:45:09Z'
updated_date: '2026-12-22T22:52:46Z'
labels:
  - security
  - technical
dependencies:
  - STORY-040.02
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0007-apparatus-p3-capability-boundary-after-accept.md
  - docs/adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md
  - docs/adr/0010-gate-preprod-workload-certificate-ca.md
  - docs/adr/0012-apparatus-http-knative-par-binding.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 88000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Close the pre-production Apparatus P3/P4 security gates ([ADR 0010](../../../../../../docs/adr/0010-gate-preprod-workload-certificate-ca.md) and [ADR 0012](../../../../../../docs/adr/0012-apparatus-http-knative-par-binding.md)) before enabling untrusted third-party plugins: require cryptographic Kubernetes workload attestation on `/lazaret/enroll`, eliminate DNS-rebinding TOCTOU in `NamedConnectorProxy`, and isolate `aiforall-plugins` pods inside `Kata Containers` microVMs (or `gVisor` `runsc`) with cold-wake UI feedback.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E4 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 3). **Delivery wave:** Wave 3 (Mandatory Gate Before Untrusted Third-Party Plugins). **Relative effort:** XL (`~4.0 weeks` including cluster node-pool runtime qualification).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Depends on: [STORY-040.02](story-040.02%20-%20Replace-static-S2S-tokens-with-short-lived-X.509-mTLS-peer-SAN-allowlists-in-rustycog-http.md)

## Verified Code Starting Points, Performance & UX Guardrails

1. **Attested `/lazaret/enroll` & immediate serial revocation (`services/Lazaret/infra/src/identity.rs`, closes [ADR 0010](../../../../../../docs/adr/0010-gate-preprod-workload-certificate-ca.md)):**
   - Require callers of `POST /lazaret/enroll` to present both:
     a. a projected Kubernetes `ServiceAccount` token (`TTL <= 10 min`, audience `lazaret-enroll`) validated via Kubernetes `TokenReview` extracting `(namespace, service_account, pod_uid)`; and
     b. a single-use enrollment nonce issued by `apparatus-operator` for that exact `(binding_id, generation, pod_uid)`.
   - Back `Lazaret`'s workload CA with `OpenBao` PKI (replacing local `generate-if-absent` in-memory/file CA defaults in production) with short leaf TTLs (`<= 1 h`) and immediate serial revocation in `Lazaret`'s admission cache upon `BindingState::Unbind` or `Suspended`.
2. **Connect-time DNS anti-rebinding in `NamedConnectorProxy` (`services/Lazaret/infra/src/connector_proxy.rs`):**
   - Implement a custom `reqwest::dns::Resolve` resolver attached to `NamedConnectorProxy`'s `reqwest::Client` (keeping `.no_proxy()` from PR #160).
   - On every resolution, inspect all returned `IpAddr` entries and reject the dial before `connect()` if **any** address falls in loopback (`127.0.0.0/8`, `::1`), RFC 1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), link-local / cloud IMDS (`169.254.0.0/16`, `fe80::/10`), CGNAT (`100.64.0.0/10`), broadcast/unspecified, multicast, or IPv6 ULA (`fc00::/7`). Return only the validated `SocketAddr` list to `reqwest` so a `TTL=0` DNS rebind cannot swap the IP between check and socket connect (`0 µs` overhead on pooled keep-alive sockets; `1-3 ms` on cold dial only).
3. **Kernel isolation (`Kata Containers` / `gVisor`) & Knative cold-start QoL ([ADR 0012](../../../../../../docs/adr/0012-apparatus-http-knative-par-binding.md)):**
   - Assign `runtimeClassName: kata` (on KVM-enabled cloud/bare-metal plugin node pools) or `runtimeClassName: gvisor` (`runsc` fallback where `/dev/kvm` is unavailable) to all `aiforall-plugins` pods, with strict default-deny egress allowing only `lazaret.aiforall-lazaret.svc:8080`.
   - **Perf & QoL isolation:** `0.00 ms` and `0 MiB` overhead on `IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, and `Web`. Because `Kata` microVM wake-up from Knative zero replicas takes `~300-600 ms` (`+35-90 MiB` RAM/sandbox), expose cold-activation status to `Web` so the UI displays a smooth *"Waking module..."* state on first invocation after idle.
4. **Verification:** Unit/IT DNS-rebinding simulator tests (`TTL=0` public-to-`169.254.169.254` flip), unauthenticated/replayed `/lazaret/enroll` rejection ITs, and `Backend k6 E2E: required` (`E4` live cluster P4 invoke + isolation proof).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - POST /lazaret/enroll rejects unauthenticated, mismatched-pod, or replayed CSR requests by verifying projected ServiceAccount TokenReview identity and single-use operator nonces, and immediately revokes issued certificate serials on Unbind (closing ADR 0010).
- [x] #2 E2 - NamedConnectorProxy enforces connect-time reqwest::dns::Resolve IP validation, deterministically blocking direct and DNS-rebound connections to loopback, RFC 1918, link-local/IMDS (169.254.169.254), CGNAT, and IPv6 ULA ranges.
- [x] #3 E3 - All aiforall-plugins pods execute inside a dedicated Kata Containers or gVisor RuntimeClass with egress restricted exclusively to Lazaret, zero performance impact on core SaaS services, and non-blocking cold-wake UI feedback.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #177 (56/56 CI + SonarCloud + CodeQL PASS). Implemented connect-time AntiRebindingResolver blocking RFC1918/loopback/IMDS/CGNAT/ULA/IPv4-mapped-IPv6 with deterministic TTL=0 flip tests, ClusterWorkloadAttestor + atomic OperatorNonceStore + revoke_binding closing ADR 0010, concrete apparatus-kata/apparatus-gvisor RuntimeClass manifests, and default-deny Knative egress NetworkPolicy.
<!-- SECTION:FINAL_SUMMARY:END -->
