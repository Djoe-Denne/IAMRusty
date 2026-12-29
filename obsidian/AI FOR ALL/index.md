---
title: >-
  Wiki Index
category: navigation
tags: [index, navigation, wiki]
summary: >-
  Find oodhive company setup, Samba AD and browser sign-in, directory access, key recovery and the evidence for protected private projects.
provenance:
  extracted: 0.92
  inferred: 0.07
  ambiguous: 0.01
updated: 2026-12-30
sources:
  - projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230.md
  - projects/aiforall/references/security-hardening-core-and-kind-20261224.md
  - projects/aiforall/references/security-review-hardening-20261223.md
  - projects/aiforall/product-evidence/enterprise-access-and-protection.md
  - projects/aiforall/concepts/organization-project-protection.md
  - projects/iamrusty/concepts/password-verification-and-rotation.md
  - projects/aiforall/concepts/ci-test-framework-and-artifact-custody.md
  - projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220.md
  - projects/aiforall/references/ci-acceleration-p1-p6-20261220.md
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - projects/aiforall/references/session-workconnect-ldap-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
  - _sources/opencode-workconnect-provisioning-20261219/inventory.json
  - projects/aiforall/concepts/enterprise-ldap-sign-in.md
  - projects/aiforall/references/session-story-closeout-handoff-20261210.md
  - projects/aiforall/product-evidence/web-signup-account-delivery.md
  - projects/aiforall/references/session-iam-recovery-delivery-20261129.md
  - docs/history/iac-k6-qa-20261112/README.md
  - docs/history/ops-oauthconnect-20261108/README.md
  - docs/missions/20261108-ops-oauthconnect.md
  - docs/history/oauthconnect-iam-20261108/README.md
  - docs/guides/iam-oauthconnect-securite-clefs-jwks-tls.md
  - .opencode/missions/team_mvtz6p47_000q_4wmht0/reports/99-cas-minimal-windows-verifie.md
  - .opencode/missions/team_mvtz6p47_000q_4wmht0/reports/107-nettoyage-et-archivage-verifies.md
  - docs/contracts/20261029-auth-security-qualified-state.md
  - docs/missions/20261029-k6-recherche-et-enchainement.md
  - _sources/opencode-telegraph-outbox-20261027/inventory.json
  - "C:/Users/djden/.codex/attachments/486d0052-5759-4277-bcc1-9f209ce353d4/pasted-text.txt"
  - docs/adr/README.md
  - docs/apparatus-p0-implementation-prompt.md
  - docs/apparatus-p1-implementation-prompt.md
  - docs/adr/0006-apparatus-p2-reconciliation-in-process.md
  - docs/adr/0007-closeout.md
  - docs/adr/0008-apparatus-p4-k8s-isolation-outside-manifesto.md
  - docs/apparatus-p4-implementation-prompt.md
  - C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts/d5c0a4f7-e945-4de1-aa1c-8fa771ba9733/d5c0a4f7-e945-4de1-aa1c-8fa771ba9733.jsonl
---

# Wiki Index

Central entry point for this vault. Use the area indexes for full catalogs; use project hubs for service-scoped concepts, skills, and references.

## Company setup and recovery

- [[projects/aiforall/concepts/organization-project-protection|Create an organization and register a KMS]] — Choose the key owner, verify a reference, rotate versions and check backups.
- [[projects/aiforall/concepts/enterprise-ldap-sign-in|Connect employees and manage access]] — Choose Samba AD, OpenLDAP or federation, reuse a work session, map groups and verify departures.
- [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023 delivery evidence]] — Trace sign-in, withdrawal and project protection to their deployed and browser checks.
- [[projects/iamrusty/concepts/password-verification-and-rotation|Passwords and IAM key rotation]] — Change a password, recover an account and understand the limited overlap between key versions.

## Delivery and operations

- [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|Account Lifecycle Delivery (STORY-015..019), Rustls mTLS & k6 Diagnostics (PR #201)]] — ADR 0425 cross-service account suspension/deletion/erasure, `manifesto_rls_lookup` RLS & GDPR outbox purge, explicit `.use_rustls_tls()` + dual-bind readiness fixes, and k6 continue-on-failure diagnostics with mechanical fail-fast guards.
- [[projects/aiforall/references/security-hardening-core-and-kind-20261224|Core & Kind Security Hardening Wave (2026-12-24)]] — Legacy path-token invite removal, fail-closed `ext-authz` issuer, Lazaret mTLS enrollment nonces, S2S `PeerSanGuard` + 1 h Kind PKI, `< 300 s` `step_up_verified_at` end-to-end, and Kind/Helm PSS `restricted` hardening.
- [[projects/aiforall/references/security-review-hardening-20261223|Post-Fortress Security Review Hardening (PR #183 & rustycog #14)]] — Kind v1.37.0, Rust/rustycog `v0.1.1-security.1`, FIPS 204/205 PQ crypto, strict DPoP `payload_hash`, Web/MV3/Tauri hardening, supply-chain CI gate, and the Goja single-serialization k6 lesson.
- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]] — Why oodhive uses a custom receipt-driven CI/k6 test framework, how four artifact families verify digests before unzipping (with anti-500 deduplicated retries via `ops/ci/artifact_download.py`), automatic parallel PR `k6-e2e`, selective offline Goja preflight guards, and `ops/ci/budget_check.py`.
- [[projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220|k6 5-Shard Rebalance, Local-Daemon Packaging & Mechanical CI Budget Gate (PR #158)]] — 5-shard k6 E2E matrix (4/5 shards 9m49s–11m06s), `--local-daemon` + parallel unpack (1m54s–2m16s), standalone shared custody fixture, `mergeable: null` retry, and `ops/ci/budget_check.py` gate.
- [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|CI Acceleration P1–P6 & Hosted Benchmark (PR #157)]] — Flattened DAG, weighted LPT sharding, `[profile.dev.package]` crypto (`SessionCheckpoint` 50 ms spacing catch), attested `base.sha` Clippy reuse, 3-shard Kind E2E, and 28m → 17m28s full-run benchmark.
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)]] — Forensic analysis of k6 rate-limit/spacing flakes, LocalStack SQS exit 245, vitest-v8 negative BRDA, and Sonar S3699/Web coverage fixes.
- [[projects/aiforall/references/session-workconnect-s01-20261218|WorkConnect S01 and PR #132]] — Hosted evidence, ten subagent contributions and diagnosis of the LDAP 503.
- [[projects/aiforall/references/session-workconnect-ldap-20261219|PR #142: OpenLDAP, AD DS and STORY-029.02]] — Signup, administrator recovery, concurrent MFA, Argon2id, k6 evidence and directory synchronization handoff.
- [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 and PR #144]] — Historical provisioning baseline and two-generation OpenLDAP proof before deployed synchronization.
- [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|STORY-029.02 agent contributions]] — Nine final handoffs, static review verdicts, and reconciliation with later primary-session evidence.
- [[projects/aiforall/references/session-story-closeout-handoff-20261210]] — Five-story delivery handoff, published backlog reconciliation, and three independent IAM reviews.
- [[projects/aiforall/product-evidence/web-signup-account-delivery|Web signup and account settings]] — PR #97 delivery, qualified journeys, and the two open criteria. ( #iam #testing #ci)
- [[projects/aiforall/references/session-iam-recovery-delivery-20261129]] — IAM delivery, password-recovery evidence, hosted CI recovery and rollout limits.
- [[projects/aiforall/references/session-story-003-delivery-wave-20261129]] — E3/E5/E6 Build and reviewer contributions, fixture scope correction, and post-merge evidence.
- [[projects/aiforall/skills/testing-the-behavior-not-the-harness]] — How to keep tests tied to real failures and avoid maintaining an unreachable harness.

## Browse by area

- [[projects/aiforall/references/session-ci-k6-reporting-20261113]] — cette session et quatre sous-agents : pin Rust, gates, catalogue IAM/OAuth et E2E Ubuntu public.
- [[projects/aiforall/concepts/e2e-allure-pages-reporting]] — 34 checks + contrat parent, Allure/Pages et métriques honnêtes, distincts de la CI globale.
- [[projects/aiforall/concepts/functional-catalogue-and-test-evidence]] — critères indépendants des tests, assertions exactes et résultats reliés.

- [[projects/aiforall/references/session-iac-k6-qa-20261112]] — discussion et22sous-agents : IaC, Kind, k6 natif et QA au coût justifié.
- [[projects/aiforall/skills/testing-k6-fixture-first]] — déclarer les fixtures, alimenter les données par les vraies API et fermer uniquement les effets possédés.
- [[projects/aiforall/concepts/qa-proportionate-proof]] — preuve suffisante, alternatives et coût de setup, détours nécessaires vs options.

- [[projects/aiforall/references/session-ops-oauthconnect-20261108]] — raccord ops publié et revue du sous-agent : deux sessions bornées, preuves offline, pas de déploiement.
- [[projects/oauthconnect/concepts/local-ops-and-secret-distribution]] — GitHub+simulated, HTTPS public et droits OpenBao séparés.
- [[projects/aiforall/skills/deploying-oauthconnect-local]] — préparer images/PKI/deux sources privées avant activation explicite.

- [[projects/aiforall/references/session-oauthconnect-iam-20261108]] — session du6–8novembre et36feuilles : conception, essais, résultats et limites.
- [[projects/oauthconnect/oauthconnect]] — profils OAuth/OIDC, frontières IAM et navigation pédagogique.
- [[projects/oauthconnect/concepts/oidc-jwks-and-key-rotation]] ; [[projects/oauthconnect/concepts/tls-hmac-and-signatures]] — du modèle mental aux mécanismes concrets.

- [[projects/aiforall/references/auth-security-closure-20261029]] — qualification locale OAuth et Envoy, revues et limites ; pas validation production/HA/HSM.
- [[projects/aiforall/references/story-022-auth-infrastructure-estimate]] — STORY-022 launch budget, staged authentication deployment and assumptions to validate.
- [[projects/aiforall/concepts/k6-functional-linux]] — Windows natif le12novembre puis Ubuntu CI le13 ; E2E/Pages qualifiés, CI globale rouge sur une IT Manifesto.
- [[projects/iamrusty/decisions/0412-oauth-transaction-browser-binding]] — Accepted/Implemented pour le laboratoire local, après preuve Chrome/Envoy finale.

- [[projects/index]] — service hubs and project knowledge areas
- [[concepts/index]] — shared concepts plus pointers into project concept indexes
- [[entities/index]] — core business nouns plus per-service entity inventories
- [[skills/index]] — portable skills plus pointers into project skill indexes
- [[references/index]] — platform references plus pointers into project reference indexes

## Project homes

- [[projects/aiforall/aiforall|oodhive]] — platform overview and roadmap
- [[projects/iamrusty/iamrusty]] — IAM and OAuth
- [[projects/hive/hive]] — organizations and permissions
- [[projects/hive-events/hive-events]] — Hive domain events
- [[projects/telegraph/telegraph]] — notifications durables, publication outbox et HTTP possédé
- [[projects/manifesto/manifesto]] — project-service MVP and RustyCog blueprint
- [[projects/lazaret/lazaret]] — P3 capability/data boundary (ADR-0007 Implemented T1–T14b)
- [[projects/rustycog/rustycog]] — shared Rust SDK (crate map: [[projects/rustycog/references/index]])
- [[projects/sentinel-sync/sentinel-sync]] — centralized OpenFGA authorization and the sync worker

## Architecture — ADR

- [[projects/aiforall/decisions/index]] — vague 2 rétroactive (0100–0502) plus JWT 0304–0309 et cloud 0600–0605.
- [[projects/manifesto/decisions/index]] — Apparatus 0001–0008 Accepted ; 0002–0008 Implemented sauf 0001 Partial ; gates 0009–0011 Proposed.
- Atlas visuel du dépôt (Mermaid, canon code) : `docs/architecture/README.md` — le wiki reste la couche conception.

## Fonctionnalité — Apparatus

- [[projects/manifesto/concepts/apparatus-p0-contracts]] — crates P0 livrées + audit + P0.1 42/42.
- [[projects/manifesto/concepts/apparatus-p1-persistence]] — persistance P1 T1–T7 (commit `7455ee5`).
- [[projects/manifesto/concepts/apparatus-p2-reconciliation]] — ticker in-process **Implemented**.
- [[projects/lazaret/lazaret]] — frontière P3 Implemented (T1–T14b ; A-DEC 2026-09-20).
- [[projects/aiforall/concepts/https-platform-mesh]] — T14b HTTPS IAM/Telegraph/Hive/Manifesto, dual-bind, CA mesh ≠ CA Lazaret.
- [[projects/manifesto/concepts/apparatus-platform]] — vision ; Factory/host encore absents. Alias [[entities/paravretius]]. Moteur P4 : [[projects/manifesto/decisions/0008-apparatus-p4-k8s]] (Accepted / Implemented). Gates : [[projects/manifesto/decisions/0009-0011-gates-preprod]]. Crate : [[projects/manifesto/concepts/apparatus-p4-operator]].
- [[projects/manifesto/references/apparatus-implementation-plan]] — phases et preuves P0–P3.

## Recent Additions

- [[projects/aiforall/references/session-iac-k6-qa-20261112]] — 23sessions accessibles distillées, sans raisonnement interne ni sorties d'outils ; k6 preuve54a19ba et QA24d2a52 distincts ( #testing #ops #reference).

- [[projects/aiforall/references/session-ops-oauthconnect-20261108]] — profil `--oauth-connect` livré, HTTPS préféré à une exception TLS ; revue statique PASS ( #oauth #ops #testing).

- [[journal/2026-11-08]] — raccord IAM v2 localement qualifié, guide approfondi et schémas versionnés horsligne ; aucun nouveau runtime ou cutover.
- [[projects/iamrusty/concepts/oauthconnect-v2-durable-context]] — nonce indépendant, PKCE et purge commitée avant complete.
- [[projects/iamrusty/decisions/0413-oauthconnect-multi-instances]] — Accepted/Partial, supersession partielle et gates externes.

- [[projects/aiforall/references/mission-telegraph-outbox-20261027]] — session et livrables de sous-agents distillés ; preuves composant/verticale distinctes, commit et gitlink publiés, réserves conservées ( #events #testing #reference).
- [[projects/telegraph/concepts/durable-notification-publication]] — notification, livraison éventuelle et événement dans la même transaction ; NoOp suspendu sans faux succès ( #events #notifications #architecture).
- [[projects/aiforall/skills/proving-leased-outbox-recovery]] — éligibilité persistée, deadline fixe et contrôle après dernier await, sans réduire la lease ( #testing #events #rust).
- [[projects/rustycog/references/rustycog-outbox]] — référence restaurée : recorder, durabilité, leases et limites de livraison ( #reference #events).
- [[projects/rustycog/references/rustycog-http]] — référence restaurée : owner HTTP, port 0, shutdown/jointure et limites de Drop ( #reference #api).

- [[projects/aiforall/references/mission-ops-kind-separation-20261019]] - mission Ensemble close : contrat+manifeste 150 fichiers, 3 lots I integrés, IT 5/5, revues BLOCK corrigées, dette churn ratifiée (#testing #docker #kubernetes #orchestration).

- [[projects/aiforall/concepts/runtime-validation-separation]] - contrat D1-D6 : nominal local-full sous bail opérateur, quatre canaux de validation séparés, ownership unique par fichier.

- [[projects/aiforall/concepts/testcontainers-resource-churn]] - dette ratifiée : 35-97 containers simultanés, flake de setup corrélé à la charge daemon, pistes de correction framework.

- [[projects/aiforall/references/mission-m6-proof-hardening-20261018]] — campagne réelle clôturée, session et sous-agents archivés, H1–H4 et enseignements persistants ; O-LIVE-1 accepté localement.

- [[projects/aiforall/references/mission-g17-m6-20261018]] — 19 sessions OpenCode, preuves G-17/m6, commentaires et ordre suivant ( #testing #rust #kubernetes).

- [[journal/2026-10-03]] — preuve 0308 complète 35 OK ; IT Docker durcies ; migration Hive org-scope ; runtime local arrêté (+8,5 Go).
- [[projects/aiforall/references/opencode-close-0308-2026-10-03]] — distillat de la session d'orchestration OpenCode.
- [[projects/aiforall/concepts/s2s-internal-token-revoke]] — contrat S2S token/revoke prouvé.
- [[projects/aiforall/concepts/local-runtime-lifecycle]] — cycle de vie Docker/Kind/WSL (nouveau canon AGENTS).
- [[projects/aiforall/skills/running-it-tests-docker]] — recette IT Docker depuis Windows (**obsolète 2026-10-07** : IT natif Windows).
- [[projects/aiforall/skills/preserving-role-permission-org-scope]] — migration role_permissions Hive.
- [[journal/2026-10-02]] — e2e Kind OK ; IT hors Kind ; 0308 toujours Partial.
- [[projects/aiforall/references/mesh-authn-close-2026-10-02]] — amendement canaux et prompt de clôture.
- [[journal/2026-09-30]] — `trust_envoy` + e2e Compose 48 OK ; rien commité oodhive.
- [[projects/aiforall/decisions/0308-mesh-authn-jwt]] — 0308 Accepted / Partial ; e2e = Kind (amendement 2026-10-02).
- [[projects/aiforall/concepts/mesh-gateway-principal-trust]] — rustycog `trusted_gateway_san`, pin `2290d45`, 401 hors SAN.
- [[projects/aiforall/skills/running-mesh-authn-e2e]] — preuve = `mesh-authn-kind-e2e.sh`.
- [[projects/aiforall/references/cursor-chat-mesh-authn-2026-09-30]] — distillat du chat `23daa0aa`.
- [[journal/2026-09-29]] — e2e Envoy 0308 : 403 sans JWT, iss/sub recréés, `x-principal-foo` encore transmis.
- [[projects/aiforall/concepts/mesh-ext-authz-opt-in]] — ext_authz opt-in, Partial ; e2e Kind du 2 oct.
- [[journal/2026-09-27]] — delta 22–27 sept. : Connect IdP, gold path, JWT 0304–0309.
- [[projects/aiforall/decisions/0304-access-jwt-trust]] — RS256 / JWKS. 0304 Partial, 0307 Implemented, 0308 et 0309 Partial.
- [[projects/aiforall/decisions/0605-gold-path-kind]] — HTTP 200 Kind, Proposed / Réalité Implemented.
- [[projects/manifesto/decisions/0009-0011-gates-preprod]] — scale, CA, pod par binding : Proposed / Unimplemented.
- [[journal/2026-09-22]] — P4-core T2–T12 ; A-DEC 0008 Implemented.
- [[projects/manifesto/concepts/apparatus-p4-operator]] — crate `apparatus-operator`.
- [[projects/aiforall/skills/running-apparatus-p4-tests]] — Docker + Kind `--test-threads=1`.
- [[projects/iamrusty/decisions/index]] — 0407–0411 Accepted / Implemented (crates Connect en HEAD).
- [[projects/aiforall/decisions/0602-observabilite-portable]] — OTLP Proposed, pas implémenté.
- [[projects/manifesto/decisions/0008-apparatus-p4-k8s]] — ADR-0008 Accepted / Implemented (Kind V1).
- [[projects/manifesto/references/0007-closeout]] — A-DEC inventaire ; APP-05 reste ouvert.
- [[projects/manifesto/references/0008-app01-reconciliation]] — méthode RATIFIÉE, pas canon.
- [[projects/manifesto/references/apparatus-p4-implementation-prompt]] — contrat TDD P4 historique ; 0008 depuis Implemented (A-DEC).
- [[journal/2026-09-20]] — HEAD `a27ea5b` : T11b–T14b + SQS ; ingest 0008 / closeout.
- [[projects/aiforall/concepts/https-platform-mesh]] — mesh HTTPS T14b (IAM 8443, Telegraph 8444, Hive 8445, Manifesto 8448).
- [[journal/2026-09-18]] — HEAD `9e85edd` : T8 `kv_purge` `f0cf1d2`, T10 enrollment `9e85edd`, flake CI SQS LocalStack.
- [[entities/paravretius]] — nom historique ; canon Apparatus / Lazaret ; absent du code.
- [[projects/lazaret/lazaret]] — P3 Partial T1–T10 (T8 file `lazaret-kv-events`, T10 `apparatus_enrollments`).
- [[journal/2026-09-17]] — HEAD `e978cd0` : P2 Implemented, Architecte, Lazaret P3 Partial.
- [[projects/aiforall/concepts/architecte-agent]] — ADR Proposed + contrat, pas 0100–0502.
- [[journal/2026-09-13]] — P2 alors Partial dans HEAD `7455ee5`.
- [[projects/manifesto/concepts/apparatus-p2-reconciliation]] — ticker, T1–T7, écarts A/D/I.
- [[projects/aiforall/decisions/index]] — 21 ADR rétroactives 0100–0502.
- [[journal/2026-09-12]] — audit P0, P1 TDD 78 tests, ban Muse Spark, vague 2 ADR.
- [[projects/aiforall/skills/running-apparatus-p1-tests]] — `cargo test --test apparatus_p1_t* -- --test-threads=1`.
- [[projects/manifesto/decisions/0001-apparatus-binding]] — [[projects/manifesto/decisions/0005-apparatus-protocol]] — pages ADR vague 1.
- [[journal/2026-09-11]] — ADR, harnais orchestrator, P0 crates + tests.
- [[projects/aiforall/concepts/orchestrator-agent-harness]] — contrôle plane Cursor.
- [[projects/aiforall/skills/running-apparatus-p0-tests]] — `cargo test --features test-harness`.
- [[journal/2026-09-09]] — eight Cursor sessions since last wiki sync.
- [[projects/aiforall/references/cursor-history-2026-09]] — visibility/join, AuthZ correction, rustycog `main` pin.
- [[projects/manifesto/concepts/immediate-membership-acl]] — DB membership gate; Suspended admin-only.
- [[projects/manifesto/concepts/membership-restore-and-cas]] — grace restore, unique owner, CAS + outbox.
- [[projects/sentinel-sync/concepts/manifesto-transport-and-ledger]] — envelope, v1 no-op, monotonic revision.
- [[projects/sentinel-sync/concepts/db-to-openfga-reconcile]] — exact project/component diff; OpenFGA 1.5 Read.
- [[projects/rustycog/references/isolated-wiremock-fixture]] — `MockServerFixture::isolated()`.
- [[projects/manifesto/concepts/org-owned-visibility-and-participation-limits]] — org-owned public/private; join is Direct/read; L-PARTNERSHIP open.
- GitHub handbook `docs/README.md` (2026-09-01) — JWT how-to, nouveau service, parcours métier. Concept JWT updated: [[projects/aiforall/concepts/jwt-issuer-vs-consumer]].
- [[concepts/architecture-coherence-across-services]] — August 2026 four-service comparison (scaffold shared, JWT/logging/errors/OpenAPI diverge).
- [[projects/aiforall/concepts/rustycog-git-submodule]] — rustycog is a pinned gitlink, not a vendored tree.
- [[projects/aiforall/skills/running-parallel-sonar-lanes]] — file-disjoint Sonar agent lanes.
- [[projects/aiforall/references/cursor-history-2026-04-to-08]] — distilled Cursor sessions since the April wiki wave.
- [[projects/rustycog/rustycog]] — hub restored ; références outbox et HTTP restaurées en octobre, autres pages de crates à vérifier.
- [[journal/2026-08-31]] — catch-up ingest note.
- [[projects/rustycog/references/rustycog-outbox]] — transaction métier commune, dispatcher, éligibilité persistée et limites des leases.
- [[projects/aiforall/roadmap]] — near-term focus on Sentinel Sync tests, DB transaction-load verification, and the RustyCog Events outbox pattern.
- [[projects/rustycog/references/rustycog-events]] — SQS fanout now uses per-event destination queues and multi-queue consumer polling in RustyCog.
- [[projects/aiforall/skills/running-aiforall-runtime-modes]] — operational workflow for microservice and `oodhive-monolith` runtime modes.
- [[projects/aiforall/references/modular-monolith-runtime]] — dual runtime mode for oodhive: standalone microservices plus the `oodhive-monolith` modular monolith.
- [[projects/rustycog/references/openfga-real-testcontainer-fixture]] — real OpenFGA testcontainer fixture, random-port config contract, and migration notes from the old wiremock fake.
