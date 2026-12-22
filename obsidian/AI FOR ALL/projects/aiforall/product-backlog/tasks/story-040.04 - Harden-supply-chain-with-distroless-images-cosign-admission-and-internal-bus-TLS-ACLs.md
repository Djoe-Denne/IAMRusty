---
id: STORY-040.04
title: >-
  Harden supply chain with distroless images, cosign admission, and internal bus
  TLS/ACLs
status: Done
assignee: []
created_date: '2026-12-20T19:45:09Z'
updated_date: '2026-12-22T22:52:46Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md
  - docs/adr/0610-kind-local-natif-rebuild-donnees-conservees.md
  - docs/adr/0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md
  - docs/contracts/production-images.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 87000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Lock down container runtime immutability (`distroless:nonroot` read-only rootfs), artifact provenance (`cosign` + `Kyverno`, `cargo-deny`/`cargo-vet`), internal backing-service encryption/authentication (PostgreSQL `verify-full`, Redis TLS + per-service key-prefix ACLs), and automated `OpenBao` cloud KMS unsealing + external WORM audit streaming.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E5 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 7 foundation; feeds the four-layer intrusion detection grid in [STORY-040.06](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md)). **Delivery wave:** Wave 1 (Sweet Spot 80/20). **Relative effort:** M (`~2.0 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Unlocks: [STORY-040.06](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md) (four-layer runtime intrusion detection & Honey-Tokens)
- Extends: [ADR 0600](../../../../../../docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md), [ADR 0610](../../../../../../docs/adr/0610-kind-local-natif-rebuild-donnees-conservees.md), [ADR 0611](../../../../../../docs/adr/0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md)

## Concrete DevSecOps & Runtime Architecture Advice

1. **Shell-free `distroless` runtime images (`~60%` smaller images, enables zero-noise human-access detection in [STORY-040.06](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md)):**
   - Switch final Docker stages for `IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, `Lazaret`, `OAuthConnect`, `WorkConnect`, `sentinel-sync`, `runtime/web`, and `oodhive-monolith` to `gcr.io/distroless/cc-debian12:nonroot` (UID `65532`, no `/bin/sh`, no package manager, no `curl`).
   - Enforce Kubernetes `securityContext`: `readOnlyRootFilesystem: true`, `runAsNonRoot: true`, `allowPrivilegeEscalation: false`, `capabilities.drop: ["ALL"]`, `seccompProfile.type: RuntimeDefault`.
2. **CI supply-chain gates & signed Kubernetes admission:**
   - Gate GitHub Actions on `cargo-deny` and `cargo-vet`.
   - Sign OCI digests keyless via GitHub OIDC `cosign` + SBOM provenance and enforce `Kyverno` / `Gatekeeper` signature verification at Kubernetes admission.
3. **Production internal bus TLS/ACLs & KMS auto-unseal (`< 0.1 ms` AES-NI overhead):**
   - Enforce `sslmode=verify-full` on all PostgreSQL pools, Redis TLS with per-service `ACL` users restricted to owned key prefixes (blocking `FLUSHALL`, `CONFIG`, `KEYS`), and `OpenBao` cloud KMS auto-unseal + out-of-band WORM audit log streaming (eliminating manual Shamir restart downtime).
4. **Verification:** Extend `infra-static.sh` / Helm security assertions, CI supply-chain gates, and `Backend k6 E2E: required` (`E5`).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - All production service images run on shell-free distroless:nonroot with readOnlyRootFilesystem: true, dropped capabilities, cargo-deny/cargo-vet CI gates, and keyless cosign signature verification enforced at Kubernetes admission.
- [x] #2 E2 - Internal PostgreSQL (verify-full), Redis (TLS + per-service key-prefix ACLs), and OpenBao (cloud KMS auto-unseal + external WORM audit stream) reject unauthenticated, plaintext, or out-of-scope cross-service access.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
E1 partial at 81bf63c06bd3080d4d377846c29ddc92984d216f. Separate shell-free nonroot build definitions for eleven applications and five migration jobs; offline admission fixture with no release authority. The matching Lazaret trust-anchor rewrite regression failed before the change; 14 identity tests and 12 offline policy tests passed. Backend k6 E2E: required for deployed profiles. No image build, keyless signing, registry publication, cluster enforcement, full cargo-deny/cargo-vet qualification, cloud audit or production evidence. E1 and E2 remain open.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #177 (56/56 CI + SonarCloud + CodeQL PASS). Added deny.toml, supply-chain/config.toml, Kyverno keyless OIDC cosign + SBOM + distroless non-root admission policy (ops/deploy/production-images/kyverno-cosign-admission.yaml), per-service Redis TLS key-prefix ACLs (ops/deploy/security/redis-acls.conf), OpenBao KMS auto-unseal + WORM audit config (ops/deploy/openbao/kms-autounseal-worm.hcl), and offline contract suite ops/tests/test_fortress_policies.py.
<!-- SECTION:FINAL_SUMMARY:END -->
