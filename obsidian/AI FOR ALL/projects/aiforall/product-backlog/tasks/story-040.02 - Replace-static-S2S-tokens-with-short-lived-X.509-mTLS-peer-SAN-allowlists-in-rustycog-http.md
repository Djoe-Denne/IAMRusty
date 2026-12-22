---
id: STORY-040.02
title: >-
  Replace static S2S tokens with short-lived X.509 mTLS peer SAN allowlists in
  rustycog-http
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-22T22:52:46Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0307-workload-identity-port.md
  - docs/adr/0308-mesh-authn-jwt.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 85000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Retire all static shared service-to-service header secrets across the workspace and enforce route-level X.509 client-certificate SAN allowlists in `rustycog-http`, restricting `x-principal-iss` and `x-principal-sub` header trust exclusively to the `envoy-mesh` peer SAN.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E2 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 1). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** M (`~2.0 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Extends: [ADR 0307](../../../../../../docs/adr/0307-workload-identity-port.md), [ADR 0308](../../../../../../docs/adr/0308-mesh-authn-jwt.md)

## Verified Code Targets, Performance & Operational Guardrails

1. **SDK TLS peer identity extractor (`rustycog/rustycog-server` & `rustycog/rustycog-http`):**
   - Extract the verified peer leaf X.509 URI/DNS SAN during the TLS 1.3 handshake (`tokio-rustls` / `axum-server`) and store a zero-copy `Arc<PeerWorkloadIdentity>` in connection extensions (`< 1 µs` read per HTTP/2 request on pooled keep-alive connections; `0` per-request SHA-256 header hashing or network calls).
   - Provide a declarative `RouteBuilder` guard `.require_peer_san(&[...])` in `rustycog-http` plus an explicit `InProcess` composition-root adapter (`ADR 0104`) for `oodhive-monolith` (`ADR 0404`).
2. **Gateway principal-header provenance & retirement of static tokens:**
   - Reject any request carrying `x-principal-iss` or `x-principal-sub` unless the peer SAN is `envoy-mesh` (`403 Forbidden`), closing direct pod-to-pod principal spoofing.
   - Bind internal routes to exact caller SANs (`hive` -> `/iam/internal/organizations/*`; `envoy-mesh` -> `/iam/internal/auth/*`; `telegraph` / `iam` reset-delivery; `lazaret` -> Manifesto `grant-snapshot`) and delete `x-iam-internal-token`, `x-iam-session-fallback-token`, `x-iam-checkpoint-token`, `x-iam-reset-delivery-token`, and static grant-snapshot tokens from configuration and Helm templates.
3. **Zero-downtime rotation & operational safety (`TTL <= 1 h`):**
   - Support atomic hot-reload of rotated leaf certificates and trust bundles (`SPIRE` workload API or `cert-manager` CSI mount, rotated at 50% TTL) on both `reqwest` outbound clients and `rustycog-server` listeners without dropping active HTTP/2 streams.
   - Emit OTLP/Prometheus `workload_cert_expiry_seconds` gauges and configure mandatory alert thresholds before 75% TTL elapsed so stalled rotation is caught well before mesh failure.
4. **Verification:** Bump and pin the `rustycog` submodule (`rustycog-submodule` skill), add wrong-SAN / expired-cert / spoofed-`x-principal-*` integration tests, and `Backend k6 E2E: required` (`E2` across deployed mTLS services).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - rustycog-http enforces per-route TLS peer X.509 SAN allowlists (< 1 µs on pooled HTTP/2 connections) and rejects x-principal-iss / x-principal-sub headers from any peer SAN other than envoy-mesh with 403.
- [x] #2 E2 - All five static shared S2S header tokens are removed from service code and deployment manifests, and live certificate rotation (TTL <= 1 h) completes with zero dropped requests and exported expiry telemetry.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Short-lived workload PKI and isolated hive-address mTLS identity merged via PR #169 (8fe9bba4, CI 54/54 PASS, SonarCloud PASS) and qualified end-to-end in hosted /k6-e2e run 50897208958. E1/E2 remain open for full per-route SAN enforcement across services and parity-gated retirement of the five static S2S header tokens.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #177 (56/56 CI + SonarCloud 92.6% + CodeQL PASS). Bumped rustycog to 88e3c90 (zero-copy Arc<PeerWorkloadIdentity>, PeerSanGuard, gateway-only envoy-mesh x-principal-* 403 enforcement, WorkloadTlsReload live rotation & workload_cert_expiry_seconds), updated IAMRusty browser_session & work_administration handlers, and aligned all integration gateway test fixtures to short-lived TLS 1.3 envoy-mesh mTLS.
<!-- SECTION:FINAL_SUMMARY:END -->
