# Contrats d'implémentation

Décisions structurelles écrites par l'architecte (`architecte`) : API, ports,
formats d'événements, contrats de migration, invariants. **Canon secondaire** :
un contrat découle d'une ADR (`docs/adr/`) ou prépare une ADR `Proposed`.

Conventions :

- Nom : `<slug>.md` (anglais ou français, kebab-case, sans date — l'historique
  vit dans git).
- Tout contrat est **référencé** : lien depuis l'ADR concernée, ou depuis la
  ligne d'index de `docs/adr/README.md` si l'ADR n'existe pas encore.
- Cycle : un contrat ne modifie pas une ADR `Accepted` ; s'il la contredit,
  l'architecte ouvre la mise à jour d'ADR (Proposed) et signale l'écart.
- Give `test-engineer` and `implementer` the contract's file path before work
  starts. A chat summary is not the contract.

Contrats :

- [`account-lifecycle.md`](account-lifecycle.md)
  — Proposed: account suspension, pending deletion, limited follow-up, community responsibility planning, organization/project archival and unarchival, and definitive content erasure; companion to ADR 0425 (`STORY-015`–`STORY-019`).

- [`work-connect.md`](work-connect.md)
  — Proposed: enterprise LDAP/SAML bridge and its OIDC boundary; companion to ADR 0419.

- [`production-images.md`](production-images.md)
  — Isolated shell-free application and migration targets, offline admission checks and release prerequisites for the proposed ADR 0511.

- [`iam-browser-session.md`](iam-browser-session.md)
  — Proposed / Partial: IAM-owned browser sign-in, key-possession proofs, protected account access, renewal and termination; companion to ADR 0415.

- [`browser-session-edge-admission.md`](browser-session-edge-admission.md)
  — Replicated browser admission, replay protection and bounded fallback.
  See the [current platform-user access contract](platform-user-auth-retirement.md)
  for browser-only access and recovery deadlines.

- [`tenant-vault.md`](tenant-vault.md)
  — Proposed: per-use authorization, organization-bound records and transaction-local PostgreSQL scope. See ADR 0324.

- [`web-signup-account.md`](web-signup-account.md)
  — Proposed: Web signup, profile editing and explicit provider linking; companion to ADR 0416.

- [`password-recovery-session-liveness.md`](password-recovery-session-liveness.md)
  — Accepted / Partial: immediate revocation of prior platform access and renewal after successful password recovery.

- [`password-recovery-replica-admission.md`](password-recovery-replica-admission.md)
  — Accepted / Unimplemented: replica freshness, bounded fallback and deployed qualification for STORY-003 v4 E3.

- [`password-recovery-reserved-fallback.md`](password-recovery-reserved-fallback.md)
  — Proposed / Unimplemented: opt-in IAM connection reservation and aggregate fallback qualification for STORY-003 v4 E3.

- [`oauth-provider-intents.md`](oauth-provider-intents.md)
  — Proposed: separate provider Login, Signup and Link with browser-bound intent and explicit mutation boundaries.

- [Enterprise delivery](enterprise-delivery.md)
  — Deployed evidence and open provider boundaries. Start with the
  [integration guide](../guides/enterprise-setup.md) for configuration examples.

- [`enterprise-provisioning.md`](enterprise-provisioning.md)
  — Accepted / Partial: one authority per population, explicit association, ordered reconciliation and recovery.

- [`controlled-directory-provisioning.md`](controlled-directory-provisioning.md)
  — Controlled enrollment, sealed directory reads, approval, access checks and evidence limits.

- [`scim.md`](scim.md)
  — Conditional SCIM 2.0 user, group and direct membership changes.

- [`organization-custody.md`](organization-custody.md)
  — Immutable modes, project publication, version dependencies and snapshot recovery.

- [`private-project-materials.md`](private-project-materials.md)
  — Proposed: editor access, author-only drafts and jobs, message attachments, protected search and local summaries.

- [`password-verifier.md`](password-verifier.md)
  — Account-bound Argon2id and HMAC verification, operator inputs, admission and rotation.

- [`organization-connections.md`](organization-connections.md)
  — Proposed: administrator-scoped revisions, explicit test and activation, sign-in admission and account association.

- [`k6-scenario-registration.md`](k6-scenario-registration.md)
  — Proposed: shared scenario registration and run-bound evidence for STORY-020.

- [`request-limits.md`](request-limits.md)
  — Request shapes, collection limits and runtime PostgreSQL settings for STORY-040.01.

- [`web-e2e-coverage-and-contract-proof.md`](web-e2e-coverage-and-contract-proof.md)
  — Proposed / Implemented: unified Vitest + Playwright V8 LCOV admission, stateful DPoP Contract Twin, and four-layer formal/differential Web-backend compatibility proof; companion to ADR 0510.

- [`apparatus-knative-runtime.md`](apparatus-knative-runtime.md)
  — cible **Acceptée le 2026-10-20** de l’ADR 0012 : Serving/KPA par binding, activation à zéro, identité et gates bloquantes ; Réalité Unimplemented, pas de GO implémentation tant que les preuves de campagne manquent (pins B5 via spike séparé).

- [`20261018-m6-proof-hardening.md`](20261018-m6-proof-hardening.md)
  — contrat test-side m6 : garde de cible, oracles CLI, canary et captures ; pas de promotion ADR.

- [`0412-oauth-exact-route-envoy-proof.md`](0412-oauth-exact-route-envoy-proof.md)
  — preuve E2E exact-route de l'ADR 0412. Ne promeut pas la Réalité.

- [`ops-kind-runtime-validation-separation.md`](ops-kind-runtime-validation-separation.md)
  — séparation ops runtime/validation : nominal local-full, interface validation (smoke/curl/E2E), bail opérateur. Annexe manifeste de tri : [`ops-kind-runtime-validation-manifest.md`](ops-kind-runtime-validation-manifest.md). Proposed, lien secondaire vers l'ADR 0606 sans nouvelle ADR ; aucune commande exécutée.

- [`telegraph-notification-outbox.md`](telegraph-notification-outbox.md)
  — Proposed : notification/livraison/outbox same-txn, disabled/no-op suspendu, cycle de vie SQS cancellation-safe autorisé (sous-lot T2 préalable), oracles AC1–AC7 ; prépare l'ADR complémentaire 0313, sans modifier 0301.

- [`local-full-github-additive-activation.md`](local-full-github-additive-activation.md)
  — Proposed / Partial : composition privée GitLab+GitHub et lectures cohérentes
  livrées ; activation initiale du full existant, provenance courante et promotion
  ready non livrées. Aucun déploiement ou départ E2E déduit de cette tranche.

- [`local-full-iam-preimage-qualification.md`](local-full-iam-preimage-qualification.md)
  — Proposed / Unimplemented : qualification initiale et post-snapshot IAM.
  Exception locale de lecture ciblée choisie le 2026-11-04 ; méthode d'ancre et
  tests attendent admission native. Identité courante non prouvée = activation
  toujours bloquée avant écrit, aucun droit de lecture général.

- [`local-full-telegraph-e2e-inverse.md`](local-full-telegraph-e2e-inverse.md)
  — Constat sourcé : inverse actuel non qualifié, garde avant signup conservée.
  Le §8 fixe l'exception locale de rétention consentie pour un seul run ; noyau
  Ops et QA hermétique livrés ; qualification IAM native complète et activation
  encore manquantes.
  Le défaut strict demeure. Solutions applicatives durables toujours Proposed,
  sans correctif Rust ou lancement déduit des seuls tests hermétiques.
