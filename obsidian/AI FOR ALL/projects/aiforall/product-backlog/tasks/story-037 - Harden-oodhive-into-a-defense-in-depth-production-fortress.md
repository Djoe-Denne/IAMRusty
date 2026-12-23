---
id: STORY-037
title: Harden oodhive into a defense-in-depth production fortress
status: Done
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-23T20:22:00Z'
labels:
  - security
  - epic
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0415-iam-browser-session-proof-binding.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/adr/0010-gate-preprod-workload-certificate-ca.md
  - docs/adr/0012-apparatus-http-knative-par-binding.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/references/security-review-hardening-20261223.md
priority: high
ordinal: 76000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Harden all oodhive functional services (`IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, `Lazaret`, `Web`, and the Envoy/PostgreSQL/Redis/OpenBao/Kubernetes runtime) into an eight-pillar zero-trust defense-in-depth fortress against determined technical adversaries after the Wave-0 security audit remediation (`350f3b33`, PR #160).

## Architectural Mandates & Global Budgets ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md))

1. **Steady-state hot-path latency ceiling (`<= +1.2 ms` cumulative, `~+1.05 ms` target):**
   - **Zero-cost formal multi-tenant Non-Interference (`0 ns` runtime):** `Verus` (Z3 SMT) + `Kani` proofs on `crates/tenant-vault` (`VerifiedTenantCap<OrgGhost>`) erase completely at compile time while removing PostgreSQL's C RLS engine from the confidentiality TCB via `AES-256-GCM` `AAD` binding.
   - **Redis Pub/Sub push invalidation** (`0 µs` AuthZ read cost, `< 100 ms` purge with SQS-flight tombstones), **`60 s` zeroized in-memory DEK caching** (`~5 µs` AES-NI vs `+2-4 ms` uncached `OpenBao` RPCs), **persistent HTTP/2 keep-alive S2S mTLS SAN checks** (`< 1 µs`), and **scalar-only PostgreSQL RLS** (`< 0.1 ms`).
   - **Isolated P4 sandbox overhead (`0.00 ms` core SaaS):** `Kata Containers` / `gVisor` costs apply solely to `aiforall-plugins` pods.
2. **Four-layer zero-noise intrusion detection (catches breaches even with stolen valid credentials):**
   - **Human access detection:** `distroless` + `Flux` GitOps means `0` normal human pod access -> external WORM Audit Logs alert in `< 5 s` on any `pods/exec`, `kubectl debug`, `portforward`, non-owner `secrets/get`, or out-of-band non-`Flux` mutation even by `cluster-admin`.
   - **Unattested external source detection:** Hardware TPM 2.0 device-bound mTLS + FIDO2 blocks stolen credentials replayed from external hosts/ASNs and raises `UnattestedExternalSource` P0 alerts; `IAMRusty` triggers step-up on mid-session ASN/`JA4` drift.
   - **Kernel eBPF behavioral kill-switch (`Cilium Tetragon`):** Deterministic post-boot Rust syscall & socket profiles immediately `Sigkill` any `execve`, `memfd_create`, post-boot SA-token read, or unauthorized L3/L4 socket.
   - **Active deception (`0%` false-positive Honey-Tokens):** Inert decoy K8s Secrets, `OpenBao` paths, PostgreSQL `canary_organization_id` rows, and decoy internal HTTP routes fire instant `100%`-confidence intrusion alerts on first read.
3. **End-user Quality of Life (QoL) & Progressive Trust contract:**
   - **Zero daily prompts:** Invisible DPoP `sha256(body)` binding; Passkey/TOTP step-up (`< 300 s`) limited strictly to 6 rare destructive mutations; NAT-safe rate budgets (IP on anonymous `/auth/*`, principal on authenticated routes); instant `@handle` invites + 1-click cross-account email linking.
   - **Progressive Web Code Transparency:** Offline hardware-key (`YubiKey 5 FIPS`) signed manifests in **Sigstore `Rekor`** verified locally by an out-of-band Web Store extension (`< 5 ms`) or zero-remote-JS **`Tauri` desktop shell**, with `100%` frictionless Standard/degraded fallback on unextended/mobile browsers and optional `Hive` High-Security Org policies.

## Business & Functional Stories

- [STORY-038 — Invite collaborators safely through verified email or direct handles without link hijacking](story-038%20-%20Invite-collaborators-safely-through-verified-email-or-direct-handles-without-link-hijacking.md)
- [STORY-039 — Confirm destructive organization and account actions with fresh step-up proof and instant revocation](story-039%20-%20Confirm-destructive-organization-and-account-actions-with-fresh-step-up-proof-and-instant-revocation.md)
- [STORY-040 — Protect legitimate team traffic under abuse while isolating tenant data and untrusted plugins](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md)
- [STORY-041 — Verify Web and desktop client code integrity locally with graceful browser fallback and strict organization policies](story-041%20-%20Verify-Web-and-desktop-client-code-integrity-locally-with-graceful-browser-fallback-and-strict-organization-policies.md)

## Technical Delivery Tasks (Ordered by Phased ROI Waves)

### Wave 1 — Sweet Spot 80/20 & Active Detection (`~9.5 weeks`, `~+0.48 ms` hot-path, `0` daily friction)
- [STORY-040.01 — Enforce Envoy L7 protocol guards, NAT-safe principal rate budgets, closed Serde DTOs, and SQL timeouts](story-040.01%20-%20Enforce-Envoy-L7-protocol-guards-NAT-safe-principal-rate-budgets-closed-Serde-DTOs-and-SQL-timeouts.md) *(Pillar 6 — Effort: S/M, unblocked quick win)*
- [STORY-038.01 — Hash bearer tokens at rest and deliver verified-email invitations via Telegraph](story-038.01%20-%20Hash-bearer-tokens-at-rest-and-deliver-verified-email-invitations-via-Telegraph.md) *(Pillars 4a & 5b — Effort: M)*
- [STORY-038.02 — Deliver frictionless @handle in-app invitations and cross-account email-linking UX](story-038.02%20-%20Deliver-frictionless-handle-in-app-invitations-and-cross-account-email-linking-UX.md) *(Pillar 5b QoL — Effort: M, depends on STORY-038.01)*
- [STORY-039.02 — Propagate sub-100ms OpenFGA cache invalidations via Redis Pub/Sub across manual access removals](story-039.02%20-%20Propagate-sub-100ms-OpenFGA-cache-invalidations-via-Redis-Pub-Sub-across-manual-access-removals.md) *(Pillar 5a — Effort: S/M)*
- [STORY-040.02 — Replace static S2S tokens with short-lived X.509 mTLS peer SAN allowlists in rustycog-http](story-040.02%20-%20Replace-static-S2S-tokens-with-short-lived-X.509-mTLS-peer-SAN-allowlists-in-rustycog-http.md) *(Pillar 1 — Effort: M)*
- [STORY-040.04 — Harden supply chain with distroless images, cosign admission, and internal bus TLS/ACLs](story-040.04%20-%20Harden-supply-chain-with-distroless-images-cosign-admission-and-internal-bus-TLS-ACLs.md) *(Pillar 7 foundation — Effort: M)*
- [STORY-040.06 — Deploy four-layer intrusion detection across WORM human-access audit, TPM source binding, Tetragon eBPF syscalls, and Honey-Tokens](story-040.06%20-%20Deploy-four-layer-intrusion-detection-across-WORM-human-access-audit-TPM-source-binding-Tetragon-eBPF-syscalls-and-Honey-Tokens.md) *(Pillar 7 detection grid — Effort: M, depends on STORY-040.04)*

### Wave 2 — Formally Proved Bulkheads & Scoped Step-Up (`~8.5 weeks`, `~+0.57 ms` on mutations, `0 ns` proof cost)
- [STORY-039.01 — Bind mutating browser DPoP proofs to request payload digests and enforce scoped step-up freshness](story-039.01%20-%20Bind-mutating-browser-DPoP-proofs-to-request-payload-digests-and-enforce-scoped-step-up-freshness.md) *(Pillar 2 — Effort: L, depends on STORY-022.04)*
- [STORY-040.03 — Add zeroized in-memory DEK envelope caching and PostgreSQL NOBYPASSRLS tenant isolation](story-040.03%20-%20Add-zeroized-in-memory-DEK-envelope-caching-and-PostgreSQL-NOBYPASSRLS-tenant-isolation.md) *(Pillar 4b — Effort: L, depends on STORY-032.03)*
- [STORY-040.07 — Prove multi-tenant logical non-interference formally in crates/tenant-vault with Verus and Kani](story-040.07%20-%20Prove-multi-tenant-logical-non-interference-formally-in-crates-tenant-vault-with-Verus-and-Kani.md) *(Pillar 4.4 formal proof — Effort: M/L, depends on STORY-040.03)*

### Wave 3 — Client Code Transparency & Untrusted P4 Plugin Gate (`~8.5 weeks`, `0.00 ms` server hot-path)
- [STORY-041.01 — Publish reproducible Web manifests signed by offline hardware keys to Rekor and ship the Store verifier extension](story-041.01%20-%20Publish-reproducible-Web-manifests-signed-by-offline-hardware-keys-to-Rekor-and-ship-the-Store-verifier-extension.md) *(Pillar 8a — Effort: M/L)*
- [STORY-041.02 — Deliver offline-signed Tauri desktop shell and Hive progressive client-integrity policies](story-041.02%20-%20Deliver-offline-signed-Tauri-desktop-shell-and-Hive-progressive-client-integrity-policies.md) *(Pillar 8b — Effort: M, depends on STORY-041.01)*
- [STORY-040.05 — Attest Lazaret workload enrollment, block DNS-rebinding egress, and isolate plugins in Kata or gVisor](story-040.05%20-%20Attest-Lazaret-workload-enrollment-block-DNS-rebinding-egress-and-isolate-plugins-in-Kata-or-gVisor.md) *(Pillar 3 — Effort: XL, closes ADR 0010, depends on STORY-040.02)*

## Sibling Programs

- Complements [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md), [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md), and [STORY-036](story-036%20-%20Investigate-IAM-sign-in-and-authenticated-request-performance.md).
<!-- SECTION:DESCRIPTION:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Production Fortress epic delivered across 4 consolidated CI+SonarCloud+CodeQL-verified PRs: PR #176 (local CI-parity preflight), PR #177 (Wave 1: mTLS workload SANs, Lazaret attestation/anti-rebinding/Kata-gVisor, supply-chain & 4-layer IDS), PR #178 (Wave 2: DPoP payload_hash & step-up, @handle invites UX, formally proved tenant-vault & NOBYPASSRLS, dual PQ signing), PR #179 (Wave 3: Rekor-verified Web manifests, MV3 verifier extension, Tauri shell & Hive client-integrity policy).

Post-cycle Kind, Rust, and TypeScript/MV3 security review + independent counter-review hardened in consolidated PR #183 (commit 8312e0c9) and upstream rustycog PR #14 (tag v0.1.1-security.1): K8S-01..07 (Kind v1.37.0, IDS/Envoy/SQL), RUST-01..07 & NEW-01/04/07/08, FIPS 204/205 PQ crypto (STORY-022), full mutating DPoP payload_hash (NEW-02), TS-01..05 (Web/MV3/Tauri), and supply-chain CI workflow. Verified on 8312e0c9: CI 51414432246 (57/57 + SonarCloud PASS), CodeQL Rust 51414432110 (PASS), CodeQL automation 51414432055 (PASS), Supply-chain 51414432045 (PASS), Workflow security 51414432035 (PASS), and all 6/6 hosted Kind k6 E2E shards in run 51417941428 (browser-account, browser-protection, transport-oauth, enterprise-ad, enterprise-custody on attempt 1; enterprise-ldap 217/217 on attempt 3).
<!-- SECTION:FINAL_SUMMARY:END -->
