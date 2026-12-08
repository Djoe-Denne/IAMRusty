---
id: STORY-022
title: Modernize and enforce oodhive cryptography
status: Accepted intent
assignee: []
created_date: '2026-12-08T17:12:10Z'
labels: []
dependencies: []
documentation:
  - docs/adr/0304-jwt-acces-plateforme-rs256-jwks.md
  - https://www.rfc-editor.org/rfc/rfc9964.html
  - https://www.rfc-editor.org/rfc/rfc10024.html
ordinal: 37000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an oodhive platform maintainer, I want all cryptography controlled by oodhive to follow one reviewed, versioned profile, so fresh deployments use current cryptographic standards and future changes cannot silently introduce weaker or unapproved choices.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 — Current uses: Given a fresh oodhive deployment, every first-party cryptographic use and application-controlled infrastructure setting is inventoried and either conforms to the profile or has an explicit, reviewed interoperability exception with a rationale and review date.
- [ ] #2 E2 — Passwords and hashes: New passwords use salted Argon2id with benchmarked parameters no weaker than the OWASP baseline. New unconstrained generic digests use SHA-512 or SHA3-512 per the approved profile. Protocol-mandated or explicitly reviewed interoperability choices are documented.
- [ ] #3 E3 — JWTs: Platform access JWTs are issued and validated using ML-DSA-65 under RFC 9964, with JWKS, key rotation and claim validation verified across the issuer and all platform verifiers. Where a separate symmetric JWT is required, it uses HS512 with a dedicated random key of at least 64 bytes.
- [ ] #4 E4 — Sessions: Opaque session credentials contain at least 256 bits of CSPRNG output and are stored only as non-reversible verifiers. Confidential session data that must be recovered is protected by AES-256-GCM with unique nonces per key and a tested key rotation procedure.
- [ ] #5 E5 — Transport: On TLS hops controlled at both ends by oodhive, hybrid TLS 1.3 negotiates X25519MLKEM768 by default, verified per hop. Classical-only negotiation or a different approved group such as SecP384r1MLKEM1024 requires a documented exception.
- [ ] #6 E6 — Enforcement: A repository rule applies the versioned profile to all new or changed cryptography. A required CI check demonstrably rejects an unapproved algorithm, parameter profile or configuration in the covered paths. Any exception requires an explicit security review, rationale and review date.
- [ ] #7 E7 — Fresh installs only: A clean deployment passes applicable sign-in, refresh, revocation, key-rotation and transport checks using the target profile. No backfill, legacy-token compatibility window or production rollout is required.
<!-- AC:END -->
