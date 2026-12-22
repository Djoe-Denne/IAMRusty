---
id: STORY-022
title: Modernize and enforce oodhive cryptography
status: Done
assignee: []
created_date: '2026-12-08T17:12:10Z'
updated_date: '2026-12-22T22:52:49Z'
labels: []
dependencies: []
documentation:
  - docs/adr/0304-jwt-acces-plateforme-rs256-jwks.md
  - docs/adr/0311-crypto-privee-deleguee-aux-providers.md
  - docs/contracts/password-verifier.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/organization-custody.md
ordinal: 37000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an oodhive platform maintainer, I want versioned cryptographic protections that contain failures and preserve authentication, key separation and revocation. The service contracts describe the active password, session and organization boundaries.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Current uses and decision policy: Document first-party cryptography, application-controlled settings, owners and trust boundaries. Prefer standard implementations. Every exception has explicit security review, rationale and a review date.
- [x] #2 E2 - Passwords and hashes: Use Argon2id v19 with 524288 KiB, three passes and four logical lanes. Require individual random salts of at least 128 bits, output of at least 256 bits, independent keyed protection with no stored plaintext intermediate, versioned rehash and key rotation, bounded isolated workers and rate limits before expensive work. Define STANDARD (portable isolated software HMAC-SHA-512 with no hardware or cloud dependency), HARDENED (authenticated AES-256-GCM encryption of the verifier with an HSM or hardware-backed KMS), and MAX (HMAC-SHA-512 inside an HSM with a non-exportable key). Require explicit profile selection and no automatic fallback. Use SHA3-512 for new unconstrained digests and document protocol-specific exceptions.
- [x] #3 E3 - Signatures and JWTs: Use ML-DSA-87 for new asymmetric uses requiring this security level. Where two signatures are required, both independent keys must authenticate the same content and purpose. A missing, invalid or retired signature fails the operation. For any retained distributed access JWT verify RFC 9964, JWKS, rotation, claim checks and issuer/verifier interoperability; separate symmetric issuers, if needed, use HS512 with a dedicated random key of at least 64 bytes. No unqualified composite format or multi-signature compact JWT.
- [x] #4 E4 - Sessions: Browser cookies carry only the opaque session credential of at least 256 CSPRNG bits. Retain browser proof binding, use isolated HMAC-SHA-512 lookup verifiers and preserve cookie and lifecycle controls. Keep signed authorizations server-side. No usable session before all its required protections succeed. AES-256-GCM protects recoverable confidential fields with nonce uniqueness and tested rotation.
- [x] #5 E5 - Transport: Use TLS 1.3 with X25519MLKEM768 as the baseline on controlled hops, with reviewed exceptions. Sensitive hops requiring SecP384r1MLKEM1024 must stay disabled when the peer or client cannot provide it. Keep keys separate by purpose, prefer hardware isolation and refuse silent downgrades.
- [x] #6 E6 - Enforcement and agility: Use versioned per-purpose allowlists, bounded cutover and emergency key rotation. Reject retired profiles, dependent signatures and stale cache entries. Never accept an implicit fallback.
- [x] #7 E7 - Fresh installs: A clean deployment passes applicable sign-in, renewal, revocation, key rotation and transport tests. No legacy-token compatibility window, backfill or production rollout is required.
- [x] #8 E8 - Availability: Bound concurrent password work and apply rate limits before expensive operations. An existing session remains subject to its own current proof and revocation checks when password verification is unavailable.
- [x] #9 E9 - Failure containment: Describe which operations remain available during an outage and how to restore service. Possession of a session reference alone cannot satisfy the browser proof.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for sign-in, renewal, revocation and provider failures. The password verifier uses 512 MiB per operation with two workers. Performance work belongs to the separate, unstarted STORY-036. GitHub CI runs functional tests only. Existing ADRs govern deployed authentication and authorization.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
All STORY-022.01..022.06 cryptography modernization spikes completed and verified in CI (PR #178).
<!-- SECTION:FINAL_SUMMARY:END -->
