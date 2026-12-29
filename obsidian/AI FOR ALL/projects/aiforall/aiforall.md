---
title: >-
  oodhive
category: project
tags: [platform, microservices, rust, visibility/internal]
sources:
  - projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230.md
  - projects/aiforall/references/security-hardening-core-and-kind-20261224.md
  - projects/aiforall/references/security-review-hardening-20261223.md
  - projects/aiforall/product-evidence/enterprise-access-and-protection.md
  - projects/aiforall/concepts/organization-project-protection.md
  - projects/iamrusty/concepts/password-verification-and-rotation.md
  - docs/contracts/enterprise-delivery.md
  - projects/aiforall/concepts/ci-test-framework-and-artifact-custody.md
  - projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220.md
  - projects/aiforall/references/ci-acceleration-p1-p6-20261220.md
  - projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219.md
  - projects/aiforall/concepts/enterprise-ldap-sign-in.md
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - projects/aiforall/references/session-workconnect-ldap-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
  - _sources/opencode-workconnect-provisioning-20261219/inventory.json
  - projects/aiforall/product-evidence/web-signup-account-delivery.md
  - projects/aiforall/references/session-iam-recovery-delivery-20261129.md
  - docs/history/iac-k6-qa-20261112/README.md
  - docs/missions/20261112-k6-three-native-results.md
  - docs/missions/20261108-ops-oauthconnect.md
  - docs/history/ops-oauthconnect-20261108/README.md
  - docs/missions/20261031-k6-auth-handover.md
  - .opencode/missions/team_mvtz6p47_000q_4wmht0/reports/99-cas-minimal-windows-verifie.md
  - .opencode/missions/team_mvtz6p47_000q_4wmht0/reports/107-nettoyage-et-archivage-verifies.md
  - docs/contracts/20261029-auth-security-qualified-state.md
  - docs/missions/20261029-k6-recherche-et-enchainement.md
  - _sources/opencode-telegraph-outbox-20261027/inventory.json
  - _raw/opencode-m6-proof-hardening-20261018/inventory.json
  - _raw/opencode-g17-m6-20261018/inventory.json
  - README.md
  - Cargo.toml
  - runtime/monolith/Cargo.toml
  - runtime/monolith/src/runtime.rs
  - docs/reviews/iam-architecture-comparison.md
  - .agents/skills/rustycog-submodule/SKILL.md
  - C:/Users/djden/source/repos/AIForAll/.env
  - docs/adr/README.md
  - docs/adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md
  - docs/adr/0007-closeout.md
summary: >-
  RustyCog services and runtime modes, with Samba AD and Kerberos sign-in, directory withdrawal, private project processing, key rotation and delivery evidence.
provenance:
  extracted: 0.91
  inferred: 0.07
  ambiguous: 0.02
created: 2026-04-14T16:54:59.5971424Z
updated: 2026-12-30
---

# oodhive

oodhive is a Rust-based microservices workspace centered on [[projects/iamrusty/iamrusty]], [[projects/telegraph/telegraph]], [[projects/hive/hive]], [[projects/manifesto/manifesto]], [[projects/lazaret/lazaret]], the [[projects/rustycog/rustycog]] SDK (git submodule), [[projects/sentinel-sync/sentinel-sync]], and event crates such as [[projects/hive-events/hive-events]].

## Key Ideas

- [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|Account Lifecycle Delivery (STORY-015..019), Rustls mTLS & k6 Diagnostics (PR #201)]] distills ADR 0425 cross-service account suspension/deletion/erasure, `manifesto_rls_lookup` RLS hardening, explicit `.use_rustls_tls()` + `wait_dual_bind_ready` pitfalls, and k6 continue-on-failure diagnostics with mechanical fail-fast guards.
- [[projects/aiforall/references/security-hardening-core-and-kind-20261224|Core & Kind Security Hardening Wave (2026-12-24)]] documents legacy path-token invite removal, fail-closed `ext-authz` and Lazaret enrollment nonces, mTLS `PeerSanGuard` + 1 h Kind PKI, `< 300 s` step-up freshness via `POST /iam/api/browser/step-up`, and Kind/Helm PSS `restricted` hardening.
- [[projects/aiforall/references/security-review-hardening-20261223|Post-Fortress Security Review Hardening (PR #183 & rustycog #14)]] captures the full-stack Kind, Rust, FIPS 204/205 PQ crypto, strict DPoP `payload_hash`, Web/MV3/Tauri, and supply-chain hardening plus the Goja single-serialization k6 lesson.
- [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023 evidence]] connects the user workflows to the tests for Samba AD, integrated browser sign-in, group grants and protected messages.
- [[projects/aiforall/concepts/organization-project-protection|Organization and KMS setup]] follows the owner, administrator and operator through key selection, protected project publication, backup verification and partial loss.
- [[projects/aiforall/concepts/enterprise-ldap-sign-in|Work sign-in and directory access]] explains when a verified identity becomes eligible for a group rule and how a departure blocks direct grants across sessions.
- [[projects/iamrusty/concepts/password-verification-and-rotation|Password verification and rotation]] separates the account's verifier from the project key. Browser access requires a current session and a fresh proof.
- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI and test evidence]] explains how five verified build inputs reach six k6 shards. [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|PR #157]] records the earlier CI benchmark and [[projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220|PR #158]] introduced mechanical budgets before the separate AD shard.
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI flakiness and Sonar remediation (PR #149)]] documents why `auth-work-ldap`, `auth-oauth-browser`, Telegraph LocalStack SQS, and Web LCOV admission flaked or failed, and how they were fixed.
- The workspace is a [[concepts/event-driven-microservice-platform]] with shared local infrastructure (Postgres, LocalStack, OpenFGA).
- A top-level Docker Compose flow runs the services plus PostgreSQL, LocalStack, and OpenFGA.
- Two runtime modes: standalone microservice binaries and the `oodhive-monolith` modular monolith under one HTTP listener.
- Shared patterns live in [[concepts/shared-rust-microservice-sdk]]. The SDK tree is pinned as [[projects/aiforall/concepts/rustycog-git-submodule]].
- August 2026 reviews show one hexagonal scaffold with remaining gaps on JWT/JWKS, errors, OpenAPI Hive, and OpenFGA wiring — [[concepts/architecture-coherence-across-services]]. Photograph rétroactive : [[projects/aiforall/decisions/index]].
- Queue factories must surface rustycog no-ops on `/ready` — [[projects/aiforall/concepts/queue-readiness-signaling]].
- Sous OpenCode, la racine travaille directement ou devient lead Ensemble, sans orchestrateur intermédiaire ; l'historique Cursor reste dans [[projects/aiforall/concepts/orchestrator-agent-harness]]. Architecture vivante : [[projects/aiforall/concepts/architecte-agent]].
- Apparatus P0 crates live at workspace root ; P2 ticker is in Manifesto (**Implemented**) — [[projects/manifesto/concepts/apparatus-p2-reconciliation]] (ADR 0006). Frontière P3 : [[projects/lazaret/lazaret]] (ADR 0007 **Implemented** T1–T14b ; hors-jalon APP-05 / G/E / K8s-as-P3 / 2e proto). Moteur P4 : [[projects/manifesto/decisions/0008-apparatus-p4-k8s]] (ADR-0008 **Accepted** / **Implemented**, Kind V1 ; dette D-TRANSIT-TCB / D-ADMB / D-PROD). Gates préprod : [[projects/manifesto/decisions/0009-0011-gates-preprod]]. Mesh HTTPS : [[projects/aiforall/concepts/https-platform-mesh]]. Factory/host hors livré (ADR 0406).
- Historical authentication decisions: [[projects/aiforall/decisions/0304-access-jwt-trust]] and [[projects/aiforall/decisions/0308-mesh-authn-jwt]]. See the [current browser access decision](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/adr/0417-browser-only-platform-user-access.md), [[projects/iamrusty/decisions/index|identity provider decisions]] and [[projects/aiforall/decisions/0605-gold-path-kind|Kind deployment path]].

## Runtime Modes

- **OAuth fédéré** : [[projects/oauthconnect/oauthconnect]] reste un service
  externe à IAM, sans comptes propres. Le profil local explicite GitHub+simulated
  ajoute une entrée HTTPS/OpenBao ; il n'est pas une preuve de déploiement ou un
  nouveau nest monolithe. Voir
  [[projects/oauthconnect/concepts/local-ops-and-secret-distribution]].

- **Microservices:** `iam-service`, `telegraph-service`, `hive-service`, `manifesto-service`, and `lazaret-service` remain independently runnable packages.
- **Modular monolith:** `[[projects/aiforall/references/modular-monolith-runtime]]` documents the `oodhive-monolith` package, which composes IAMRusty, Telegraph, Hive, Manifesto, and Lazaret routers at `/iam`, `/telegraph`, `/hive`, `/manifesto`, and `/lazaret` while keeping SQS/event semantics unchanged.

## Roadmap

- [[projects/aiforall/product-evidence/web-signup-account-delivery|Web signup and account settings]] records what PR #97 qualified and the remaining public-project and Link policy criteria.
- [[projects/aiforall/roadmap]] still tracks Sentinel Sync tests, transactional DB load, the outbox, and IAM provider adapters. The 2026-08 wave added Sonar/Clippy policy, rustycog pinning, readiness signaling, and architecture-coherence follow-ups.

## Skills

- [[projects/aiforall/skills/testing-k6-fixture-first]] — inputs privés, slice déclarée, vrais parcours API et cleanup UID/OID ; pas d'effets métier nominaux présumés annulables.
- [[projects/aiforall/concepts/qa-proportionate-proof]] — quoi tester/comment, coût du setup challengé et détour de sécurité justifié, sans framework imposé.

- [[projects/aiforall/skills/deploying-oauthconnect-local]] — images, PKI, secrets et gates avant activation du profil HTTPS.

- [[projects/aiforall/skills/running-aiforall-runtime-modes]]
- [[projects/aiforall/skills/fixing-sonar-clippy-in-services]]
- [[projects/aiforall/skills/running-parallel-sonar-lanes]]
- [[projects/aiforall/skills/running-apparatus-p0-tests]]
- [[projects/aiforall/skills/running-apparatus-p1-tests]]
- [[projects/aiforall/skills/running-apparatus-p2-tests]]
- [[projects/aiforall/skills/running-apparatus-p4-tests]]
- [[projects/lazaret/skills/running-apparatus-p3-tests]]
- [Handbook](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/README.md): user journeys and service configuration. Agent skill: `.agents/skills/aiforall-new-service/SKILL.md`.

## Décisions

- [[projects/iamrusty/decisions/index]] — vague 3 IAM-IdP (ADR **Accepted** / **Implemented** 0407–0411)
- [[projects/aiforall/decisions/index]] — vague 2 photo + Vague 4 (0600–0602 Proposed ; 0604/0605 Réalité Implemented)
- [[projects/manifesto/decisions/index]] — vague 1 Apparatus (0002–0008 Implemented ; 0001 Partial ; 0009–0011 Proposed)

## Recent history

- 2026-12-30 — [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|PR #201 (STORY-015..019, ADR 0425)]] delivered cross-service account lifecycle, 14-day PII-free succession transfers, organization/project archival attribution, Manifesto content & Hive custody erasure, `manifesto_rls_lookup` RLS + GDPR outbox purge, 3-theme MUI UI, explicit `.use_rustls_tls()` mTLS + dual-bind readiness fixes, and k6 continue-on-failure + itemized HTTP diagnostics with deterministic guards (`71/71` CI checks including 7 Kind shards, 5 Playwright shards, and SonarCloud `90.0%` `OK` on `e1178085`).
- 2026-12-24 — [[projects/aiforall/references/security-hardening-core-and-kind-20261224|Core & Kind Security Hardening Wave]] removed `POST /hive/api/invitations/{token}/accept`, made `ext-authz` issuer and Lazaret enrollment fail-closed with mTLS operator nonces, enforced `PeerSanGuard` + 1 h Kind S2S PKI, wired `< 300 s` `step_up_verified_at` across all six high-blast-radius mutations, and lifted Kind/P4 manifests to PSS `restricted` with Redis ACL + TLSv1.3 (`ops/ci/preflight.py` verified locally; hosted CI/k6 pending PR checks).
- 2026-12-24 — PR #184 (`b8e4a926`) and the direct `master` anti-500 artifact patch added fast selective offline Goja/DPoP preflight guards (`~2.3s`, zero Docker/Kind), automatic parallel `k6-e2e` on same-repo PRs inside `ci.yml`, `work-ldap.js` `503` retry, and resilient per-shard deduplicated artifact downloads (`ops/ci/artifact_download.py`). See [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI and test evidence]] and [[projects/aiforall/references/security-review-hardening-20261223|Post-Fortress Security Review Hardening]].
- 2026-12-23 — [[projects/aiforall/references/security-review-hardening-20261223|PR #183 & rustycog PR #14 (v0.1.1-security.1)]] closed the post-Fortress Kind, Rust, and TypeScript/MV3 security review + counter-review (CI 57/57 + SonarCloud + CodeQL Rust + 6/6 hosted Kind k6 shards verified on `8312e0c9`).
- 2026-12-20 — PRs #153–156 delivered work federation, managed access, organization project protection and the independent IAM password authority. The [delivery record](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/enterprise-delivery.md) distinguishes tested revisions, simulated visual reviews and outstanding Microsoft and independent service coverage.
- [[projects/aiforall/references/session-workconnect-s01-20261218|WorkConnect S01]] — PR #132 delivered the first LDAP journey through the compiled Web application. The same session passed MFA and demonstrated both an allowed and a denied organization read.
- [[projects/aiforall/references/session-workconnect-ldap-20261219|OpenLDAP delivery and provisioning handoff]] — PR #142 verified signup, administration and competing logins before the directory and withdrawal work.
- [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 provisioning core]] — PR #144 merged dormant reader/writer/enrollment slices and a two-generation OpenLDAP witness. Interactive k6 does not qualify deployed provisioning, Microsoft AD DS, broker delivery, or effective withdrawal. See the [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine agent contributions]].

- [[projects/aiforall/references/session-iam-recovery-delivery-20261129]] — IAM delivery from provider linking to password recovery, with 37 child agent contributions and separate runtime and CI evidence.

- [[projects/aiforall/references/session-iac-k6-qa-20261112]] — discussion9–12novembre et22sous-agents distillés : IaC, cycle Kind corrigé, k6 natif54a19ba, nettoyage prudent et profils QA24d2a52. Preuves statiques/live et historique séparés.

- [[projects/aiforall/references/session-ops-oauthconnect-20261108]] — raccord ops
  publié, choix OAuth simulé/HTTPS et revue indépendante statique PASS ; aucun
  runtime ou E2E nouveau. La chaîne intégrée reste à qualifier.

- [[projects/aiforall/references/auth-security-closure-20261029]] — correctif d'autorité OAuth, Chrome réel et refus Envoy qualifiés localement ; limites production/HA/HSM conservées.
- [[projects/aiforall/concepts/k6-functional-linux]] — Windows natif puis Ubuntu CI qualifiés ; health, OAuth Chromium et SAN, preuves distinctes.
- [[projects/aiforall/references/session-ci-k6-reporting-20261113]] — session complète et quatre sous-agents ; pin Rust, gates et catalogue métier.
- [[projects/aiforall/concepts/e2e-allure-pages-reporting]] — E2E34/34, contrat parent, Allure/Pages ; CI globale Manifesto rouge distincte.
- Clôture du socle k6 mission1 vérifiée : dix copies de travail retirées après sauvegardes, équipe archivée et onze références de sauvegarde conservées. Ce bilan ne décrit pas la mission auth arrêtée avec ses arbres conservés. Le nettoyage n'est pas une qualification HTTP/Linux ; enseignements dans [[projects/aiforall/concepts/orchestrator-agent-harness]].

- [[projects/aiforall/references/mission-telegraph-outbox-20261027]] — transaction writer commune, NoOp suspendu, owner HTTP, reprise après lease puis verticaleSQS/OpenFGA/replay/403/200 ; commit39024b2 et SDKd60 publiés avec gitlink exact. Clippy antérieur/Sonar/CI restent des réserves, statuts ADR non promus.
- [[projects/telegraph/concepts/durable-notification-publication]] et [[projects/aiforall/skills/proving-leased-outbox-recovery]] — contrat livré et protocole de preuve distinct du SLA produit.

- [[projects/aiforall/references/mission-m6-proof-hardening-20261018]] — suite exécutée :21oracles, IT9+1 et m6réel1 surE:, H1–H4 archivés, revuesPASS bornés ; remplacementsK8slocaux acceptés et pièges promus en skill/règles, detteClippy conservée.

- [[projects/aiforall/references/mission-g17-m6-20261018]] — photographie antérieure : G-17/m6 verts avec commentaires,19sessions archivées ; fiabilisation alors préparée, exécutée dans la référence suivante ci-dessus.

- [[projects/aiforall/references/cursor-history-2026-09]]
- [[projects/aiforall/references/cursor-history-2026-04-to-08]]
- [[journal/2026-09-27]]
- [[journal/2026-09-22]]
- [[journal/2026-09-20]]
- [[journal/2026-09-18]]
- [[journal/2026-09-17]]
- [[journal/2026-09-13]]
- [[journal/2026-09-12]]
- [[journal/2026-09-11]]
- [[journal/2026-09-09]]
- [[journal/2026-08-31]]
- [[journal/2026-09-01]]
- [[journal/2026-09-02]]

## Open Questions

- Event crates: [[projects/hive-events/hive-events]] plus `iam-events`, `manifesto-events`, `telegraph-events` (see `docs/platform/events-outbox.md`).
- Telegraph SMS: still not a live delivery mode; handbook `docs/functional/notifications.md` documents email + in-app only.

## Sources

- [[references/aiforall-platform]] — Repository overview and shared dev workflow
- [[projects/aiforall/references/modular-monolith-runtime]] — Runtime-mode decision and monolith composition notes
- [[projects/lazaret/lazaret]] — P3 capability boundary (Implemented T1–T14b, A-DEC 2026-09-20)
- [[projects/aiforall/concepts/https-platform-mesh]] — T14b dual-bind + CA mesh
