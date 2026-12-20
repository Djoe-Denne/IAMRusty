---
title: >-
  oodhive Concepts Index
category: navigation
tags: [index, concepts, platform]
summary: >-
  Platform concepts: company key custody, enterprise sign-in, managed directory grants, IAM password protection, runtime and testing.
provenance:
  extracted: 0.95
  inferred: 0.05
  ambiguous: 0.00
created: 2026-08-31T13:30:00Z
updated: 2026-12-20
sources:
  - projects/aiforall/concepts/organization-project-protection.md
  - projects/iamrusty/concepts/password-verification-and-rotation.md
  - projects/aiforall/concepts/ci-test-framework-and-artifact-custody.md
  - projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220.md
  - projects/aiforall/references/ci-acceleration-p1-p6-20261220.md
  - projects/aiforall/concepts/enterprise-ldap-sign-in.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - docs/history/iac-k6-qa-20261112/README.md
  - .opencode/missions/team_mvtz6p47_000q_4wmht0/reports/99-cas-minimal-windows-verifie.md
---

# oodhive Concepts

- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody]] — Custom receipt-driven CI/k6 test framework, pre-unzip API `sha256:` artifact verification, weighted LPT sharding, attested `base.sha` Clippy reuse, non-mutating 5-shard `--local-daemon` Kind E2E aggregation, and mechanical CI budget gates.
- [[projects/aiforall/concepts/organization-project-protection]] — Organization creation, KMS handoff, project publication, rotation and backup recovery.
- [[projects/aiforall/concepts/enterprise-ldap-sign-in|Enterprise sign-in and directory access]] — Account linking, LDAP imports, SCIM, group rules, effective withdrawal and recovery.
- [[projects/iamrusty/concepts/password-verification-and-rotation]] — Independent IAM authority and time-limited verifier upgrades.
- [[projects/aiforall/concepts/k6-functional-linux]] — santé HTTPS, OAuth navigateur et SAN qualifiés sur slice native54a19ba ; Linux/CI différés.
- [[projects/aiforall/concepts/qa-proportionate-proof]] — méthode de tests bornée au lot, coût des fixtures/outils challengé sans abaisser les garanties requises.
- [[projects/aiforall/concepts/runtime-validation-separation]] — Ops déclaratives, cycle opérateur Kind et preuve k6 distincts, pas de qualification globale présumée.
- [[projects/aiforall/decisions/index]] — ADR vague 2 (0100–0502)
- [[projects/aiforall/concepts/rustycog-git-submodule]]
- [[projects/aiforall/concepts/queue-readiness-signaling]]
- [[projects/aiforall/concepts/jwt-issuer-vs-consumer]]
- [[projects/aiforall/concepts/mesh-ext-authz-opt-in]]
- [[projects/aiforall/concepts/mesh-gateway-principal-trust]]
- [[projects/aiforall/concepts/orchestrator-agent-harness]]
- [[projects/aiforall/concepts/architecte-agent]]
- [[projects/aiforall/concepts/https-platform-mesh]]
- [[projects/aiforall/concepts/s2s-internal-token-revoke]] — S2S token/revoke : SAN envoy-mesh + gate interne, sans JWT utilisateur.
- [[projects/aiforall/concepts/local-runtime-lifecycle]] — Docker/Kind/WSL à la demande, baux, arrêt propre et RAM.
