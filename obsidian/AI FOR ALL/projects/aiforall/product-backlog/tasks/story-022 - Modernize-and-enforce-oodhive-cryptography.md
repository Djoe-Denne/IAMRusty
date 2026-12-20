---
id: STORY-022
title: Modernize and enforce oodhive cryptography
status: In Progress
assignee: []
created_date: '2026-12-08T17:12:10Z'
updated_date: '2026-12-20T09:36:58Z'
labels: []
dependencies: []
documentation:
  - docs/adr/0304-jwt-acces-plateforme-rs256-jwks.md
  - https://www.rfc-editor.org/rfc/rfc9964.html
  - https://www.rfc-editor.org/rfc/rfc10024.html
  - docs/plans/story-022-security-max-qualification.md
ordinal: 37000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an oodhive platform maintainer, I want one reviewed and versioned SECURITY MAX profile so cryptographic failure can be contained and the platform remains available without quietly weakening authentication. The [qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md) records the current boundaries, threat model, security invariants, candidate architecture and decision matrix, reproducible experiments, capacity and user impact, residual risks, and verified standards. Approved requirements, hypotheses and evidence-gated choices are distinguished. This revision authorizes only story and experimental planning, not application implementation or deployment.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Current uses and decision policy: Inventory all first-party cryptography and application-controlled settings. Prefer standards, qualified implementations, independent cryptographic foundations and demonstrated agility; use SECURITY MAX with availability as a security gate. Every exception has explicit security review, rationale and review date.
- [ ] #2 E2 - Passwords and hashes: Qualify Argon2id at 64, 128, 256, 512 MiB, 1 GiB and 2 GiB with optimized t and p, RFC 9106 controls, and no regression below the OWASP baseline. Require individual random salts of at least 128 bits, output of at least 256 bits, independent keyed protection with no stored plaintext intermediate, versioned rehash and key rotation, bounded isolated workers and rate limits before expensive work. Define STANDARD (portable isolated software HMAC-SHA-512 with no hardware or cloud dependency), HARDENED (authenticated AES-256-GCM encryption of the verifier with an HSM or hardware-backed KMS), and MAX (HMAC-SHA-512 inside an HSM with a non-exportable key). Require explicit profile selection and no automatic fallback. Use SHA3-512 for new unconstrained digests and document protocol-specific exceptions.
- [ ] #3 E3 - Signatures and JWTs: Use ML-DSA-87 for new asymmetric uses requiring this security level. Qualify ML-DSA-87 plus category-5 SLH-DSA under ALL with independent keys for artifacts, critical documents, trust manifests, privileged authorizations and session authorizations. Keep SLH-DSA-SHAKE-256s as the reference; compare SHAKE-256f, SHA2-256s and SHA2-256f before choosing a variant per use. For any retained distributed access JWT verify RFC 9964, JWKS, rotation, claim checks and issuer/verifier interoperability; separate symmetric issuers, if needed, use HS512 with a dedicated random key of at least 64 bytes. No unqualified composite format or multi-signature compact JWT.
- [ ] #4 E4 - Sessions: Compare opaque sessions without a dual authorization, with both signatures verified on each use, with secure cached verification, and distributed ML-DSA-87 JWTs. Browser cookies carry only the opaque session credential of at least 256 CSPRNG bits (also evaluate 512); retain browser proof binding, use isolated HMAC-SHA-512 lookup verifiers, prove cookie and lifecycle controls, and keep signed authorizations server-side. No usable session before all its required protections succeed; AES-256-GCM protects recoverable confidential fields with nonce uniqueness and tested rotation.
- [ ] #5 E5 - Transport: On sensitive controlled hops qualify TLS 1.3 SecP384r1MLKEM1024 and verify the actual group per hop. Other controlled hops retain X25519MLKEM768 as baseline, with reviewed exceptions. MAX refuses silent downgrade; keep purpose-separated keys, prefer hardware isolation, and track HQC without adopting an unqualified KEM.
- [ ] #6 E6 - Enforcement and agility: Use versioned per-purpose allowlists, a required CI rule that demonstrably rejects unapproved choices, bounded progressive cutover and emergency key rotation. Retire a full profile, reject algorithms, signatures and cache entries that depend on it, and prove no algorithm confusion, signature stripping, or implicit fallback.
- [ ] #7 E7 - Fresh installs: A clean deployment passes applicable sign-in, refresh or renewal, revocation, key rotation and transport tests. Exercise profile upgrades and retirement with disposable data; no legacy-token compatibility window, backfill, or production rollout is required.
- [ ] #8 E8 - Availability and qualification: Reproduce password, signer and session benchmarks at the target of 60 successful eligible logins/s and check the proposed end-to-end P95 of 1,000 ms; record P50/P95/P99, CPU, peak RSS, total RAM, memory bandwidth, throughput, provider capacity and latency, storage/network and user impact, hostile-load behavior and infrastructure cost. Compare the SLH-DSA variants on equivalent software before sizing hardware. Account for 34,419 (256s) or 54,483 (256f) raw signature bytes per dual authorization and document measured signing, verification and storage trade-offs without silently weakening the profile.
- [ ] #9 E9 - Failure containment: Run isolated synthetic primitive and trust-boundary failures from the qualification plan. Record which guarantees survive or disappear and the tested remediation. In particular, cover possession and bearer replay separately: a valid dual authorization is not proof that its bearer credential has not been stolen.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
The subsequent owner delivery request schedules this story last and fixes Argon2id memory at 512 MiB (524288 KiB) per password operation. No production rollout, legacy verification window or backfill is required. Baseline 4280ea35 includes the enterprise and custody changes. Backend k6 E2E: required for application sign-in, renewal, revocation, provider availability and deployment effects. Existing ADRs remain authoritative where a candidate is unqualified. Local component measurements cannot establish end-to-end capacity.

The software candidate and independent provider tests are in PR #156. The signature comparison has an explicit no-qualification outcome in STORY-022.03. Do not equate operation timings with service capacity, accept hardware profiles without their provider, or enable public user JWTs. Current evidence, residual dependencies and the review window are in docs/contracts/cryptography-results.md and docs/contracts/password-verifier.md.

2026-12-20 decision: accept the measured capacity limitation for this delivery. E8 remains unmet. Keep the 60 successful eligible logins/s target, proposed end-to-end P95 of 1000 ms, 512 MiB Argon2id profile, independent MAC authority and admission controls. STORY-022.07 now owns the performance investigation, with separate measurements for login and authenticated requests. See docs/contracts/cryptography-results.md. This decision grants no production qualification or waiver of security, recovery or revocation checks.
<!-- SECTION:NOTES:END -->
