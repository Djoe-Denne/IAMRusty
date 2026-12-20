---
title: >-
  IAM password verification and key rotation
category: concepts
tags: [iam, security, architecture]
sources:
  - docs/contracts/password-verifier.md
  - docs/functional/identite.md
  - docs/guides/enterprise-setup.md
  - services/IAMRusty/config/example.toml
  - services/IAMRusty/infra/src/auth/password.rs
  - services/IAMRusty/qa/scenarii/17_password_reset_authenticated_success.md
summary: >-
  How IAM binds a verifier to an account, upgrades it during a limited overlap and preserves MFA, recovery and session checks across competing changes.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-20
updated: 2026-12-20
---

# IAM password verification and key rotation

[[projects/iamrusty/iamrusty|IAMRusty]] owns the personal password. An employer owns the directory credential. [[projects/hive/hive|Hive]] manages the binding for [[projects/aiforall/concepts/organization-project-protection|protected projects]]. Each has a separate recovery procedure.

## What the account database can verify

The `STANDARD` profile derives 32 transient bytes using Argon2id v19, 512 MiB per operation, three passes, four lanes and a fresh 16-byte salt. An independent OpenBao Transit authority checks HMAC-SHA-512 over the versioned header, a separator, the account UUID from the writer and that derivation. The database holds the versioned record. A database copy alone lacks the verification key.

The dedicated `iam-password` key is a non-exportable, non-derived 64-byte HMAC key. IAM can read its metadata and request a MAC or verification. Provisioning and rotation belong to the operator. Hive and IAM use separate identities and private CA trust with TLS 1.3, `X25519MLKEM768` and `TLS_AES_256_GCM_SHA384`. The current integration supports the software profile only.

## Which change is needed?

- **Change a known password:** **Paramètres du compte → Mot de passe → Changer le mot de passe**. The signed-in change keeps the session and authentication epoch. For a forgotten password, use **Mot de passe oublié ?** and the private email link. A successful recovery reset invalidates earlier sessions.
- **Refresh the workload credential:** replace the mounted role file atomically. IAM rereads it on each call. The HMAC key version stays unchanged.
- **Rotate the verification key:** keep `key_id`, advance `version` to the provider's latest version and coordinate IAM restarts. A stale current version closes password operations. An explicit `previous_until` can admit only the immediate predecessor, for up to 24 hours from startup. Omit overlap if the old key is compromised.
- **During overlap:** after a successful old-version check, IAM generates a new salt and verifier. The writer compares the old record and account epoch and requires password sign-in to remain enabled. This protects a concurrent password change, reset or disablement. Reprotection alone cannot complete MFA or issue a session.
- **After retirement:** accounts still using old records require verified recovery. A database restore cannot reopen the retired version.

Two password workers per instance admit work without a queue. An unavailable authority or a busy verifier can produce `503 authentication_unavailable`. This is separate from a password mismatch. An established browser session has its own current authority and proof checks. Throughput remains unverified.

[Operator inputs and rotation](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/password-verifier.md) · [User steps](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/identite.md#your-oodhive-password) · [[projects/aiforall/concepts/enterprise-ldap-sign-in|Work sign-in and local factors]] · [[projects/aiforall/aiforall|oodhive]].
