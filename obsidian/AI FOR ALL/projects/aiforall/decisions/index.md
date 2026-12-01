---
title: "Vague 2 — ADR architecture actuelle"
category: decisions
tags: [architecture, rustycog, platform, visibility/internal]
status: accepted
summary: >-
  Hub 0100–0502. IAM 0407–0411 Implemented. Cloud 0600–0602 Proposed.
  0603–0606 Réalité Partial, Statut Proposed ; J3/gold historiques conservés.
created: 2026-09-12T10:20:00Z
updated: 2026-10-08
sources:
  - docs/adr/README.md
  - docs/adr/0100-services-metier-hexagonaux-rustycog.md
  - docs/adr/0200-it-infra-reelle-rustycog-testing.md
  - docs/adr/0300-crates-events-contrat-sans-transport.md
  - docs/adr/0400-iamrusty-identite-hexagonale.md
  - docs/adr/0500-config-typee-et-compose-local.md
  - docs/adr/0600-cloud-portable-opentofu-k8s-gitops.md
  - docs/adr/0601-cluster-trust-namespaces-standalones.md
  - docs/adr/0602-observabilite-portable-otlp-lgtm.md
  - C:/Users/djden/.cursor/projects/c-Users-djden-source-repos-AIForAll/agent-transcripts/6de9b375-2f3a-4301-9342-b9a00323c9a8/6de9b375-2f3a-4301-9342-b9a00323c9a8.jsonl
provenance:
  extracted: 0.88
  inferred: 0.10
  ambiguous: 0.02
---

# Vague 2 — ADR architecture actuelle

Canon git : `docs/adr/README.md`. Ces ADR **photographient le dépôt tel qu’il est** (12 septembre 2026). `Accepted` = cible ratifiée rétroactivement. `Implemented` / `Partial` = réalité du code.

Ne pas confondre avec la [[projects/manifesto/decisions/index|vague 1 Apparatus]] (`0001`–`0008`) : 0002–0008 **Implemented** (Kind V1) sauf **0001 Partial**.

## Numérotation par plages

Pas un compteur global. Un sujet hexagonal n’est **pas** `0006`.

| Plage | Sujet | Page wiki |
|---|---|---|
| 0001–0099 | Apparatus | [[projects/manifesto/decisions/index]] |
| 0100–0199 | Hexagone / crates | [[projects/aiforall/decisions/0100-hexagone-rustycog]] |
| 0200–0299 | Tests IT, mocks, files | [[projects/aiforall/decisions/0200-strategie-tests]] |
| 0300–0399 | Events, outbox, AuthN/AuthZ | [[projects/aiforall/decisions/0300-events-authz]], [[projects/aiforall/decisions/0304-access-jwt-trust]], [[projects/aiforall/decisions/0308-mesh-authn-jwt]] |
| 0400–0499 | Services et runtimes | [[projects/aiforall/decisions/0400-services-runtime]] |
| 0500–0599 | Config, CI, rustycog | [[projects/aiforall/decisions/0500-plateforme-qualite]] |
| 0600–0699 | Cloud / IaC / GitOps / cluster | [[projects/aiforall/decisions/0600-cloud-portable]], [[projects/aiforall/decisions/0601-cluster-topology]], [[projects/aiforall/decisions/0602-observabilite-portable]], [[projects/aiforall/decisions/0603-tranche-locale]], [[projects/aiforall/decisions/0604-j3-overlay-demo-monolith]], [[projects/aiforall/decisions/0605-gold-path-kind]], [[projects/aiforall/decisions/0606-local-full-kind-isole]] |

Agents Cursor dédiés (Grok 4.6 Extra High) : `adr-hexagonal-rustycog`, `adr-testing-strategy`, `adr-events-authz`, `adr-services-runtime`, `adr-platform-quality` — voir [[projects/aiforall/concepts/orchestrator-agent-harness]].

## Admission JWKS — S-10

[[projects/aiforall/decisions/0310-admission-epochs-budget-jwks]] — Canon `docs/adr/0310-admission-epochs-budget-jwks.md`, **Accepted / Partial** : ratification initiale le 2026-10-04 ; calcul/capacité partiellement supersédés par 0312 le 2026-10-08, autres invariants conservés. [[projects/aiforall/decisions/0311-signing-simplification]] — **0311–0312 Accepted / Implemented**, Accept explicite de Djoé Denne le 2026-10-08 ; implémentation livrée, slots prouvés, units + IT IAM vertes sur master attestées par l’utilisateur (pas artefact CI archivé). Aucune clôture sécurité globale S-10 ni preuve E2E implicite. S-11 guard endpoint/UID reste distinct dans [[projects/aiforall/decisions/0606-local-full-kind-isole]]. Contrats historiques §§14–15, calcul/capacité remplacés par 0312.

## Réconciliation source 2026-10-04

Canon : `docs/adr/README.md`. 0304/0308/0412 **Accepted / Partial** ; 0603–0606 **Proposed / Partial**. SDK `ca2e35fcd56279e9e52625d0df9381f240f3390d` publié/sélectionné et SDK22 purs PASS selon parent ; aucune compilation root complète ni preuve IAM/mesh/full intégrée nouvelle. D6 render112 = source/offline. J3/gold restent historiques ; nouveau contexte full autorisé après IT, legacy étranger intact. 0404/0500 et cibles futures0600–0602 inchangés ; aucune Accept implicite.

## Réconciliation signing/OAuth — 2026-10-08

Canons : `docs/adr/0311-crypto-privee-deleguee-aux-providers.md`, `docs/adr/0312-admission-jwks-par-slots-bornes.md` et `docs/adr/0412-oauth-transaction-persistante-liee-navigateur.md`. 0311–0312 **Accepted / Implemented** ; 0412 **Accepted / Partial**, units + IT vertes attestées par l’utilisateur, **E2E finale exact-route/Envoy restante** : [[projects/iamrusty/decisions/0412-oauth-transaction-browser-binding]]. La section datée 2026-10-04 ci-dessus reste historique, pas l’état actuel des preuves IAM.

## Partial connus

- **0202** — files opt-in côté producteurs ; Telegraph IT encore allumée.
- **0301** — outbox same-txn Hive/Manifesto ; IAM txn séparée ; Telegraph sans outbox.
- **0406** — P0 contrats + KV ; Factory / host hors livré (encore Partial) ; moteur P4 = ADR-0008 **Implemented** (Kind V1).
- **0501** — fmt/Clippy/Sonar en place ; gate `new_coverage` 80 % non tenu (~73 %).

**NATS** n’est pas un transport du dépôt (`QueueConfig` = SQS / Kafka / Disabled).

## Vague 3 — IAM living (hors cette photographie)

Les ADR **0407–0411** (IdP fédérés, `Accepted` / Réalité `Implemented`) ne photographient pas le dépôt 12 sept. Canon git : `docs/adr/0407`–`0411`. Pointeurs wiki : [[projects/iamrusty/decisions/index]]. Elles **ne font pas** partie de cette vague 2 ; ne pas les fusionner dans [[projects/aiforall/decisions/0400-services-runtime]].

## Vague 4 — Cloud portable (hors cette photographie)

Les ADR **0600–0602** (déploiement portable + topologie cluster + observabilité OTLP, `Proposed` / `Unimplemented`) ne photographient pas le dépôt. Canon git : `docs/adr/0600`–`0602`. Contrat : `docs/platform-cloud-v1-implementation-contract.md`. Pointeurs : [[projects/aiforall/decisions/0600-cloud-portable]], [[projects/aiforall/decisions/0601-cluster-topology]], [[projects/aiforall/decisions/0602-observabilite-portable]].

Elles **ne font pas** partie de cette vague 2 et **ne se fusionnent pas** dans [[projects/aiforall/decisions/0500-plateforme-qualite]] (0500 reste la photo Compose/CI ; l'écart openbao/lazaret/mesh du Compose actuel est **cité** dans 0600/0601, pas « corrigé » ici). **0411** est alloué (slug IdP). **0009–0011** sont alloués (gates préprod, [[projects/manifesto/decisions/0009-0011-gates-preprod]]). **0503** reste libre. P4 ([[projects/manifesto/decisions/0008-apparatus-p4-k8s]]) s'insère dans cette plateforme ; 0600 **n'est pas** une ADR Apparatus.

| ADR | Décision | Note |
|---|---|---|
| [[projects/aiforall/decisions/0600-cloud-portable]] | Trois couches ; OpenTofu ; GKE (`gcp`) premier adapter ; Flux + Kustomize | living Vague 4 ; Q3 → 0602 |
| [[projects/aiforall/decisions/0601-cluster-topology]] | 4+1 Deployments ; ns `aiforall-*` | ferme le Non décidé K8s de 0404 sans l'éditer |
| [[projects/aiforall/decisions/0602-observabilite-portable]] | Plan A câble rustycog ; plan B LGTM/Tempo derrière collector | ferme Q3 0600 sans SuperSéder 0600 |
| [[projects/aiforall/decisions/0603-tranche-locale]] | Première tranche = locale A+B | Proposed / Partial |
| [[projects/aiforall/decisions/0604-j3-overlay-demo-monolith]] | Overlay démo monolithe kind ; résultat J3 historique | Proposed / Réalité courante Partial |
| [[projects/aiforall/decisions/0605-gold-path-kind]] | HTTP200 J3 historique, DNS = Service du Pod | Proposed / Réalité courante Partial |
| [[projects/aiforall/decisions/0606-local-full-kind-isole]] | Lab Kind full dédié 1+2, legacy préservé, dépendances/états in-cluster | Proposed / Partial ; source/offline, pas preuve runtime |

## Related

- [[projects/aiforall/aiforall|oodhive]]
- [[projects/aiforall/decisions/0600-cloud-portable]]
- [[projects/aiforall/decisions/0601-cluster-topology]]
- [[projects/aiforall/decisions/0602-observabilite-portable]]
- [[projects/iamrusty/decisions/index]]
- [[concepts/architecture-coherence-across-services]]
- [[concepts/integration-testing-with-real-infrastructure]]
- [[journal/2026-09-12]]
- [[projects/aiforall/decisions/0304-access-jwt-trust]]
- [[projects/aiforall/decisions/0308-mesh-authn-jwt]]
- [[projects/aiforall/decisions/0605-gold-path-kind]]
- [[journal/2026-09-27]]
- [[journal/2026-09-22]]
- [[journal/2026-09-20]]


## Signing IAM — propositions0311/0312

- [[projects/aiforall/decisions/0311-signing-simplification]] —0311 Proposed/Partial ;0312 Proposed/Unimplemented. Aucun changement du protocole Apparatus/Lazaret ni supersession effective0310.
