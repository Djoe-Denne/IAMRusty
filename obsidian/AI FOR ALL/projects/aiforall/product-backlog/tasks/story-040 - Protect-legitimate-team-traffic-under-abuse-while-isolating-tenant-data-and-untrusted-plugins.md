---
id: STORY-040
title: >-
  Protect legitimate team traffic under abuse while isolating tenant data and
  untrusted plugins
status: Done
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-22T22:52:50Z'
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
As a platform operator or enterprise team member, I want abusive traffic, compromised queries, lateral pod movement, untrusted third-party plugins, and stolen credentials contained and detected immediately by formally proved tenant bulkheads, kernel sandboxes, and zero-noise intrusion tripwires without throttling colleagues behind shared corporate NATs.

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Related: [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md), [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md), [STORY-036](story-036%20-%20Investigate-IAM-sign-in-and-authenticated-request-performance.md)
- Technical work: [STORY-040.01](story-040.01%20-%20Enforce-Envoy-L7-protocol-guards-NAT-safe-principal-rate-budgets-closed-Serde-DTOs-and-SQL-timeouts.md), [STORY-040.02](story-040.02%20-%20Replace-static-S2S-tokens-with-short-lived-X.509-mTLS-peer-SAN-allowlists-in-rustycog-http.md), [STORY-040.03](story-040.03%20-%20Add-zeroized-in-memory-DEK-envelope-caching-and-PostgreSQL-NOBYPASSRLS-tenant-isolation.md), [STORY-040.04](story-040.04%20-%20Harden-supply-chain-with-distroless-images-cosign-admission-and-internal-bus-TLS-ACLs.md), [STORY-040.05](story-040.05%20-%20Attest-Lazaret-workload-enrollment-block-DNS-rebinding-egress-and-isolate-plugins-in-Kata-or-gVisor.md), [STORY-040.06](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md), [STORY-040.07](story-040.07%20-%20Prove-multi-tenant-logical-non-interference-formally-in-crates-tenant-vault-with-Verus-and-Kani.md)

References: [ADR 0511 — Fortress Hardening](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) · [ADR 0010 — Workload CA Gate](../../../../../../docs/adr/0010-gate-preprod-workload-certificate-ca.md) · [ADR 0012 — Knative Per-Binding Runtime](../../../../../../docs/adr/0012-apparatus-http-knative-par-binding.md) · [ADR 0510 — Web-Backend Contract Proof](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)

## Research, Security Rationale & Detection/QoL Guardrails

- **QoL guardrail (NAT-safe rate budgets):** Source-IP / subnet (`/24` IPv4, `/64` IPv6) rate limits apply strictly to unauthenticated endpoints (`/auth/*`, recovery) so 50-200 coworkers behind one corporate NAT gateway never throttle one another; authenticated traffic budgets key on `(principal_iss, principal_sub)` and `organization_id`.
- **Formally proved logical multi-tenant Non-Interference ([STORY-040.07](story-040.07%20-%20Prove-multi-tenant-logical-non-interference-formally-in-crates-tenant-vault-with-Verus-and-Kani.md), `0 ns` runtime cost):** `crates/tenant-vault` enforces compile-time `VerifiedTenantCap<OrgGhost>` tokens proved deductively in `Verus` (Z3) and `Kani`, sealing records with per-tenant `AES-256-GCM` (`AAD = org_id || ...`) so even a hypothetical PostgreSQL C RLS bug fails GCM authentication (`1 - 2^-128`) and leaks zero cross-tenant bytes.
- **Four-layer zero-noise breach detection ([STORY-040.06](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md)) — catching breaches even with valid stolen credentials:**
  1. **Human access detection:** Zero-human-touch `distroless` + `Flux` GitOps means any `pods/exec`, `kubectl debug`, `portforward`, non-owner `secrets/get`, or out-of-band non-`Flux` mutation in external WORM Audit Logs triggers a `< 5 s` P0 alert even under valid `cluster-admin` credentials.
  2. **Unattested external source detection:** Control-plane access requires hardware TPM 2.0 device-bound mTLS + FIDO2; valid credentials replayed from external hosts/ASNs fail at the perimeter and fire an `UnattestedExternalSource` P0 alert.
  3. **Kernel behavioral detection (`Cilium Tetragon` eBPF):** Any post-boot `execve`, `memfd_create`, SA-token file read, or unauthorized L3/L4 socket from a Rust pod triggers immediate kernel `Sigkill` + P0 alert.
  4. **Zero-false-positive Honey-Tokens:** Inert decoy K8s Secrets, `OpenBao` paths, PostgreSQL `canary_organization_id` rows, and decoy internal routes fire an instant `100%`-certainty alert + credential quarantine on first read.
- **Backend k6 E2E:** `required` (`E1-E6`).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Credential-stuffing, oversized JSON payloads, malformed headers, and unknown DTO fields are rejected at the edge without throttling multiple authenticated colleagues sharing the same corporate or campus NAT IP.
- [x] #2 E2 - Every internal service-to-service call and gateway principal header is authenticated by short-lived workload X.509 peer SANs; static shared S2S header secrets are retired and spoofed pod-to-pod principal headers fail closed with 403.
- [x] #3 E3 - Tenant data access is sealed by a Verus/Kani-proved TenantVault capability kernel (0 ns runtime overhead) paired with 60 s zeroized DEK caches and DML-only NOBYPASSRLS PostgreSQL policies so logical bugs or SQL RLS defects cannot leak cross-tenant plaintext.
- [x] #4 E4 - Untrusted Apparatus P4 plugins cannot enroll in Lazaret without attested Kubernetes identity, cannot reach internal or cloud-metadata IPs via DNS rebinding, and run inside dedicated kernel-isolated sandboxes with clear UI feedback on cold wake-up.
- [x] #5 E5 - Production containers run shell-free and read-only from cosign-verified digests over TLS-authenticated internal buses with per-service Redis ACLs and automated OpenBao cloud KMS unseal.
- [x] #6 E6 - Four-layer runtime detection raises < 5 s P0 alerts (and quarantines/Sigkills offending sessions or pods) on human pod/secret access in external WORM audit logs, valid credentials replayed from non-TPM external sources, anomalous Rust kernel syscalls/egress in Tetragon eBPF, or any read of SQL/K8s/OpenBao Honey-Tokens.
<!-- AC:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Completed via STORY-040.01..040.07 across PR #177 and PR #178.
<!-- SECTION:FINAL_SUMMARY:END -->
