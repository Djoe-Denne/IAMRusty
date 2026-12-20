---
id: STORY-037
title: Harden oodhive into a defense-in-depth production fortress
status: Accepted intent
assignee: []
created_date: '2026-12-20T19:45:07Z'
updated_date: '2026-12-20T19:45:10Z'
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
priority: high
ordinal: 76000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Harden all oodhive functional services (`IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, `Lazaret`, `Web`, and the Envoy/PostgreSQL/Redis/OpenBao/Kubernetes runtime) into a zero-trust defense-in-depth fortress against determined technical adversaries after the Wave-0 security audit remediation (`350f3b33`, PR #160).

## Architectural Mandates & Global Budgets ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md))

1. **Steady-state hot-path latency ceiling (`<= +1.2 ms` cumulative, `~+1.05 ms` target):**
   - **Redis Pub/Sub push invalidation** for local OpenFGA permission caches (`0 µs` steady-state read cost, `< 100 ms` cluster-wide purge with SQS-flight tombstones) instead of synchronous Redis lookups on every permission read.
   - **Bounded `60 s` `zeroize`-on-drop in-memory DEK caching** for per-tenant `AES-256-GCM` envelope encryption (`~5 µs` AES-NI vs `+2-4 ms` uncached `OpenBao` Transit RPCs per record).
   - **Persistent HTTP/2 keep-alive pools** for S2S X.509 mTLS peer SAN allowlists in `rustycog-http` (`< 1 µs` per request after TLS 1.3 handshake).
   - **Purely scalar composite-indexed PostgreSQL RLS predicates** under `DML-only` `NOBYPASSRLS` roles (`< 0.1 ms`; SQL subqueries inside RLS policies are prohibited).
   - **Strict P4 plugin isolation:** `Kata Containers` microVM / `gVisor` overhead (`+35-90 MiB` RAM, `~300-600 ms` cold wake-up under Knative scale-to-zero) is 100% confined to `aiforall-plugins` pods (`0.00 ms` impact on core SaaS services).
2. **End-user Quality of Life (QoL) zero-daily-friction contract:**
   - **Zero prompts on routine usage:** WebCrypto ES256 DPoP `sha256(body)` binding is invisible; Passkey/TOTP step-up (`auth_time < 300 s`) triggers solely on six rare irreversible mutations and auto-replays the user's action on confirmation.
   - **NAT-safe abuse budgets:** IP / `/24` / `/64` rate budgets apply only to anonymous endpoints (`/auth/*`, recovery); authenticated traffic switches to `(principal_iss, principal_sub)` budgets so corporate/campus NAT cohorts never throttle one another.
   - **Frictionless verified invitations:** Strict verified-email binding ships with instant `@handle` in-app invitations via `Telegraph` (`0 s` SMTP delay) and a one-click *"Add and verify this invited email on my current account"* continuation screen instead of dead-end `403` errors.

## Business & Functional Stories

- [STORY-038 — Invite collaborators safely through verified email or direct handles without link hijacking](story-038%20-%20Invite-collaborators-safely-through-verified-email-or-direct-handles-without-link-hijacking.md)
- [STORY-039 — Confirm destructive organization and account actions with fresh step-up proof and instant revocation](story-039%20-%20Confirm-destructive-organization-and-account-actions-with-fresh-step-up-proof-and-instant-revocation.md)
- [STORY-040 — Protect legitimate team traffic under abuse while isolating tenant data and untrusted plugins](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md)

## Technical Delivery Tasks (Ordered by Phased ROI Waves)

### Wave 1 — Sweet Spot 80/20 (`~8.0 weeks`, `~+0.48 ms` hot-path, `0` daily friction)
- [STORY-040.01 — Enforce Envoy L7 protocol guards, NAT-safe principal rate budgets, closed Serde DTOs, and SQL timeouts](story-040.01%20-%20Enforce-Envoy-L7-protocol-guards-NAT-safe-principal-rate-budgets-closed-Serde-DTOs-and-SQL-timeouts.md) *(Pillar 6 — Effort: S/M, unblocked quick win)*
- [STORY-038.01 — Hash bearer tokens at rest and deliver verified-email invitations via Telegraph](story-038.01%20-%20Hash-bearer-tokens-at-rest-and-deliver-verified-email-invitations-via-Telegraph.md) *(Pillars 4a & 5b — Effort: M)*
- [STORY-038.02 — Deliver frictionless @handle in-app invitations and cross-account email-linking UX](story-038.02%20-%20Deliver-frictionless-handle-in-app-invitations-and-cross-account-email-linking-UX.md) *(Pillar 5b QoL — Effort: M, depends on STORY-038.01)*
- [STORY-039.02 — Propagate sub-100ms OpenFGA cache invalidations via Redis Pub/Sub across manual access removals](story-039.02%20-%20Propagate-sub-100ms-OpenFGA-cache-invalidations-via-Redis-Pub-Sub-across-manual-access-removals.md) *(Pillar 5a — Effort: S/M)*
- [STORY-040.02 — Replace static S2S tokens with short-lived X.509 mTLS peer SAN allowlists in rustycog-http](story-040.02%20-%20Replace-static-S2S-tokens-with-short-lived-X.509-mTLS-peer-SAN-allowlists-in-rustycog-http.md) *(Pillar 1 — Effort: M)*
- [STORY-040.04 — Harden supply chain with distroless images, cosign admission, internal bus TLS/ACLs, and Tetragon eBPF](story-040.04%20-%20Harden-supply-chain-with-distroless-images-cosign-admission-internal-bus-TLS-ACLs-and-Tetragon-eBPF.md) *(Pillar 7 — Effort: M/L)*

### Wave 2 — Account & Tenant Data Bulkheads (`~6.5 weeks`, `~+0.57 ms` on mutations)
- [STORY-039.01 — Bind mutating browser DPoP proofs to request payload digests and enforce scoped step-up freshness](story-039.01%20-%20Bind-mutating-browser-DPoP-proofs-to-request-payload-digests-and-enforce-scoped-step-up-freshness.md) *(Pillar 2 — Effort: L, depends on STORY-022.04)*
- [STORY-040.03 — Add zeroized in-memory DEK envelope caching and PostgreSQL NOBYPASSRLS tenant isolation](story-040.03%20-%20Add-zeroized-in-memory-DEK-envelope-caching-and-PostgreSQL-NOBYPASSRLS-tenant-isolation.md) *(Pillar 4b — Effort: L, depends on STORY-032.03)*

### Wave 3 — Mandatory Production Gate Before Untrusted P4 Plugins (`~4.0 weeks`, `0.00 ms` core SaaS)
- [STORY-040.05 — Attest Lazaret workload enrollment, block DNS-rebinding egress, and isolate plugins in Kata or gVisor](story-040.05%20-%20Attest-Lazaret-workload-enrollment-block-DNS-rebinding-egress-and-isolate-plugins-in-Kata-or-gVisor.md) *(Pillar 3 — Effort: XL, closes ADR 0010, depends on STORY-040.02)*

## Sibling Programs

- Complements [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md) (cryptographic primitives, Argon2id 512 MiB profiles, post-quantum agility), [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md) (enterprise federation, SCIM/LDAP cutoffs, and organization KMS custody), and [STORY-036](story-036%20-%20Investigate-IAM-sign-in-and-authenticated-request-performance.md) (non-CI authentication capacity characterization).
<!-- SECTION:DESCRIPTION:END -->
