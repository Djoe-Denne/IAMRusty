---
id: STORY-040.04
title: >-
  Harden supply chain with distroless images, cosign admission, internal bus
  TLS/ACLs, and Tetragon eBPF
status: Accepted intent
assignee: []
created_date: '2026-12-20T19:45:09Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md
  - docs/adr/0610-kind-local-natif-rebuild-donnees-conservees.md
  - docs/adr/0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 87000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Lock down container runtime immutability, artifact provenance, internal backing-service encryption/authentication, automated `OpenBao` KMS unsealing, and kernel-level runtime anomaly containment across all production deployment profiles.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E5 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 7). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** M/L (`~2.5 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Extends: [ADR 0600](../../../../../../docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md), [ADR 0610](../../../../../../docs/adr/0610-kind-local-natif-rebuild-donnees-conservees.md), [ADR 0611](../../../../../../docs/adr/0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md)

## Concrete DevSecOps & Runtime Architecture Advice

1. **Shell-free `distroless` runtime images (`~60%` smaller images, faster cold pulls):**
   - Switch final Docker stages for `IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, `Lazaret`, `OAuthConnect`, `WorkConnect`, `sentinel-sync`, `runtime/web`, and `oodhive-monolith` to `gcr.io/distroless/cc-debian12:nonroot` (UID `65532`, no `/bin/sh`, no `apt`, no `curl`).
   - Enforce Kubernetes `securityContext`: `readOnlyRootFilesystem: true`, `runAsNonRoot: true`, `allowPrivilegeEscalation: false`, `capabilities.drop: ["ALL"]`, `seccompProfile.type: RuntimeDefault` (mounting an explicit memory/size-bounded `emptyDir` at `/tmp` only where required).
   - Operator QoL note: document `kubectl debug --profile=restricted` + OTLP traces ([ADR 0602](../../../../../../docs/adr/0602-observabilite-portable-otlp-lgtm.md)) for incident inspection instead of `kubectl exec /bin/sh`.
2. **CI supply-chain gates & signed Kubernetes admission:**
   - Gate GitHub Actions on `cargo-deny` (advisories, licenses, bans, sources) and `cargo-vet` audited crate exemptions.
   - Sign published OCI digests keyless via GitHub OIDC `cosign` + CycloneDX/SPDX SBOM attestation and enforce `Kyverno` / `Gatekeeper` signature verification in cluster admission.
3. **Production internal bus TLS/ACLs & KMS auto-unseal (`< 0.1 ms` AES-NI overhead):**
   - Enforce `sslmode=verify-full` on all PostgreSQL connections, Redis TLS with per-service `ACL` users restricted to owned key prefixes (blocking dangerous commands like `FLUSHALL`, `CONFIG`, `KEYS`), and `OpenBao` cloud KMS auto-unseal + WORM append-only audit sink (upgrading [ADR 0611](../../../../../../docs/adr/0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md)'s local Shamir 1/1 profile and improving availability across pod restarts).
4. **eBPF runtime tripwires (`Cilium Tetragon`, `< 1%` node CPU):**
   - Deploy `TracingPolicy` rules matching the Rust service binaries: any unexpected `execve` syscall or outbound TCP connect outside the service's contracted upstreams emits a high-severity alert and immediately `Sigkill`s / quarantines the pod.
5. **Verification:** Extend `infra-static.sh` / Helm security assertions, CI supply-chain checks, and `Backend k6 E2E: required` (`E5` smoke + negative admission/ACL assertions on authorized Kind/staging cluster).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - All production service images run on shell-free distroless:nonroot with readOnlyRootFilesystem: true, dropped capabilities, cargo-deny/cargo-vet CI gates, and keyless cosign signature verification enforced at Kubernetes admission.
- [ ] #2 E2 - Internal PostgreSQL (verify-full), Redis (TLS + per-service key-prefix ACLs), and OpenBao (cloud KMS auto-unseal + WORM audit sink) reject unauthenticated, plaintext, or out-of-scope cross-service access.
- [ ] #3 E3 - Tetragon eBPF policies monitor service namespaces (< 1% CPU overhead) and terminate/alert on any unexpected child-process execve or unauthorized outbound network connection.
<!-- AC:END -->
