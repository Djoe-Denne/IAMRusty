# Architecture Decision Records

Décisions d’architecture **acceptées, proposées ou rejetées**, distinctes des notes de conception.

| Couche | Rôle | Où |
|---|---|---|
| Conception | Vision, protocoles, écarts code, plan de livraison | Wiki Manifesto (`obsidian/AI FOR ALL/projects/manifesto/`) |
| Décision | Un choix irréversible (ou coûteux à changer), avec alternatives | **Ici** (`docs/adr/`) |
| Handbook | État actuel du code et recettes d’implémentation | `docs/` (hors `adr/` et `reviews/`) ; atlas visuel [`architecture/`](../architecture/README.md) |

`docs/project/Archi.md` est l’ADR historique du Project Service (cible 2024–2025, en partie caduque). Ne pas y empiler Apparatus.

## Règles

1. **Une décision par ADR.** Pas un dossier de conception recollé.
2. **Le titre est la décision**, pas le thème (« Le binding est une extension 1:1 de ProjectComponent », pas « Bindings »).
3. **Statut** : `Proposed` → `Accepted` (revue explicite, typiquement PR) → `Superseded` / `Rejected`. Une note wiki `status: proposed` n’est pas une ADR acceptée.
4. **Ne pas ADR (Apparatus)** : matrices de tests P2+, SLO, qui peut publier, rétention — tant que ça reste un arbitrage ouvert (`APP-02` … `APP-07` dans le plan wiki). **`APP-01`** (moteur d’isolation, registry, signature, admission, processus) est **ADRé** : [0008](0008-apparatus-p4-k8s-isolation-outside-manifesto.md). Les ADR rétroactives 0100+ documentent l’architecture **déjà en place** (hexagone, crates, tests, services).
5. **Les notes wiki restent.** Une ADR cite ; elle ne remplace pas bindings, capabilities, Factory, UI.
6. **Décision et réalité sont indépendantes.** `Accepted` signifie que la cible est ratifiée ; `Unimplemented`, `Partial` ou `Implemented` décrit ce que réalise le dépôt. Une ADR acceptée n’autorise pas à présenter la fonctionnalité comme livrée.
7. **Accepter tôt les invariants qui figent P0.** Reporter les mécanismes qui dépendent de P2/P4 (worker, lease/fencing, moteur d’isolation, pipeline OCI).
8. **Traçabilité non circulaire.** La baseline Apparatus est le document utilisateur et le wiki commité le 9 septembre 2026 (`d0664e3`). Un hub wiki mis à jour après une ADR ne constitue pas une preuve indépendante de son acceptation.

## Vague 1 — Apparatus (0001–0008 Accepted ; 0012 Accepted le 2026-10-20 ; 0009, 0010 Proposed ; 0011 Rejected)

| ID | Décision | Réalité | Notes wiki |
|---|---|---|---|
| [0001](0001-apparatus-binding-owned-by-manifesto.md) | Binding = `ProjectComponent` 1:1, propriété métier Manifesto | Partial | bindings, plan |
| [0002](0002-apparatus-contract-first.md) | Contrats + Apparatus KV de référence avant Factory et host | Implemented | A-DEC 2026-09-22 ; Kind V1 ; Factory/host = P5/P6 après ; dette D-TRANSIT-TCB / D-ADMB / D-PROD |
| [0003](0003-apparatus-untrusted-plugin.md) | Code auteur hors des processus privilégiés | Implemented | isolation Kind/Calico + 4 SA invoke ; harness test-only OK |
| [0004](0004-apparatus-capability-gateway.md) | Gateway seule I/O ; KV plateforme ; pas de bearer IAM | Implemented | capabilities — gateway réseau = Lazaret invoke (P3 T7) |
| [0005](0005-apparatus-same-protocol-valid-verified.md) | Même protocole ; admission, `VALID`, `VERIFIED` et installabilité distincts | Implemented | Adm-A = source `VALID` ; Adm-B jamais source (`D-ADMB`) ; `VERIFIED` = P6 après |
| [0006](0006-apparatus-p2-reconciliation-in-process.md) | Réconciliation P2 = contrôleur in-process Manifesto, sans infra réelle | Implemented | bindings, plan — Accepted 2026-09-12 |
| [0007](0007-apparatus-p3-capability-boundary-after-accept.md) | Frontière P3 = BC Lazaret, distinct de Manifesto ; 0006 G et E restent | Implemented | Accepted 2026-09-13 ; Réalité Implemented (A-DEC 2026-09-20) ; holes hors-jalon, ne bloquent plus Implemented |
| [0008](0008-apparatus-p4-k8s-isolation-outside-manifesto.md) | Moteur P4 = K8s hors Manifesto ; Cosign + Transit ; admission worker-only ; operator+Jobs ; enveloppe ≠ image CRI ; 4 SA | Implemented | Accepted 2026-09-20 ; Implemented A-DEC 2026-09-22 ; Kind = V1 ; dette D-TRANSIT-TCB / D-ADMB / D-PROD ; [0008-closeout.md](0008-closeout.md) |
| [0009](0009-gate-preprod-scale-on-demand-isolation-instance.md) | Legacy always-on pods shared by digest are acceptable outside production; on-demand scaling and explicit instance isolation are required before production | Unimplemented | Proposed. [0012](0012-apparatus-http-knative-par-binding.md) is the accepted mechanism; closing 0009 still requires 0012 Implemented and reviewed evidence for 0009's own criteria. |
| [0010](0010-gate-preprod-workload-certificate-ca.md) | CA logicielle / CSR vs keypair OK hors prod ; **bloquante avant prod** (modalité d’émission + autorité CA) | Unimplemented | Proposed 2026-09-25 ; complète 0007, ne le SuperSède pas ; mécanisme CSR/keypair/produit CA Non décidé |
| [0011](0011-apparatus-p4-pod-par-binding.md) | Ancienne proposition : Pod par binding piloté par l’operator | Unimplemented | **Rejected 2026-10-19**, rejet explicitement autorisé ; proposition historique conservée, remplacée par [0012](0012-apparatus-http-knative-par-binding.md), sans supersession d’une Accepted |
| [0012](0012-apparatus-http-knative-par-binding.md) | HTTP plugins use Knative Serving/KPA per project and binding, with logical activation, declaration at zero replicas and authorized invocation through Lazaret | Unimplemented end to end; control and projection code present | **Accepted 2026-10-20** (B1–B6); B5 pin resolution and the live campaign in the [contract](../contracts/apparatus-knative-runtime.md) remain open. Only 0008's plugin runtime management is superseded; 0009 and 0010 remain open. |

Ratification 0001–0005 : revue orchestrée du 2026-09-10. ADR-0002 / 0003 / 0005 : Réalité **Implemented** (A-DEC 2026-09-22 ; chaîne Kind M1–M6 ; Kind = V1) ; Factory/host = P5/P6 **après** ; dette D-TRANSIT-TCB / D-ADMB / D-PROD. ADR-0006 : Accept explicite utilisateur du 2026-09-12 (checklist A–M figée). `Accepted` fixe la cible ; T1–T7 + writer backoff §D sont livrés (Réalité Implemented). ADR-0007 : Accept explicite utilisateur du 2026-09-13 (« accepté ») ; checklist 1–14 ratifiée ; G et E **non levées**. Réalité **Implemented** (A-DEC 2026-09-20 ; T1–T14b livrés) ; holes (`APP-05`, G/E, pas K8s-as-P3, pas de second protocole) **hors-jalon**, ne bloquent plus Implemented. Inventaire de clôture : [0007-closeout.md](0007-closeout.md). ADR-0008 : ratification chat « Je valide tout. Je ratifie tout. » du 2026-09-20 (même force que 0007 « accepté ») ; README L17 / L158 : `Accepted` typiquement après PR — **écart documenté** comme 0006/0007. Réalité **Implemented** (A-DEC 2026-09-22 ; T2–T12 `apparatus-operator` + Kind `apparatus-p4-it` + M1–M6) ; dette TCB **hors-jalon**, ne bloque plus Implemented. Inventaire de clôture : [0008-closeout.md](0008-closeout.md).

## Traçabilité de la baseline du 9 septembre

| Recommandation documentée | Décision canonique | Encore ouvert |
|---|---|---|
| Propriété métier Manifesto | ADR-0001 | Split admit vs signer encore ouvert (0008) |
| Processus privilégiés séparés du plugin | ADR-0003 | Déploiement des workers |
| Migration 1:1, UUID et ACL `component` conservés | ADR-0001 | Migration P1 |
| Un Apparatus canonique du même type par projet | ADR-0001 | Plusieurs instances hors V1 |
| Identité d’installation immuable, jamais `latest` | ADR-0002 | Artifacts P4 = 0008 (Implemented, Kind V1) |
| Desired/observed, génération, lease et fencing | ADR-0006 | Colonnes et sémantique figées ; Réalité Implemented |
| Gateway = ACL ∩ consentement ∩ politique | ADR-0004 | Livrée P3 (Lazaret) ; restes `APP-05` / `APP-03` / `APP-06` |
| Runtime managed, plugin isolé | ADR-0003 | Moteur = ADR-0008 (Implemented) |
| Host à créer ; UI schema ou bundle statique | ADR-0002 (contrat seulement) | Sécurité du host avant P5 |
| KV par binding ; secrets par référence | ADR-0004 | Restes `APP-03` / `APP-06` ; secrets = 0007 T12 |
| Git → artifacts → conformance → admission | ADR-0008 | Réalité Implemented (closeout [0008-closeout.md](0008-closeout.md)) |
| Même protocole ; `VALID` distinct de `VERIFIED` | ADR-0005 | Publishers (`APP-02`) |

Hub wiki : `obsidian/AI FOR ALL/projects/manifesto/decisions/index.md`.

## Schéma de numérotation

Les identifiants ne sont **pas** un seul compteur global. Plages thématiques :

| Plage | Sujet | Statut typique |
|---|---|---|
| **0001–0099** | Apparatus (plateforme) | 0001 `Partial`, 0002–0008 `Implemented` ; **0012** `Accepted` (2026-10-20) / `Unimplemented` ; **0009, 0010** `Proposed` / `Unimplemented` ; **0011 Rejected** / `Unimplemented`, historique ; 0012 = mécanisme désigné de 0009 ; prochain libre **0013+** |
| **0100–0199** | Hexagone RustyCog / responsabilités des crates | Rétroactif, architecture actuelle |
| **0200–0299** | Tests (IT vs unitaires, mocks vs infra réelle) | Rétroactif |
| **0300–0399** | Événements, outbox, AuthN/AuthZ | 0300–0303 : rétroactif ; **0304** Accepted / Partial ; **0305** Accepted / Implemented ; **0306** Accepted / Partial ; **0307** Accepted / Implemented ; **0308–0309** Accepted / Partial ; **0310** Accepted / Partial (calcul/capacité partiellement supersédés par 0312) ; **0311–0312** Accepted / Implemented (ratification 2026-10-08) |
| **0400–0499** | Services du workspace et runtimes | 0400–0406 : rétroactif Vague 2 ; **0407+ : vivant IAM-IdP** (0407–0412 `Accepted` / `Implemented` ; 0413 `Accepted` / `Partial`, contrat v2 et socle OAuth/configuration/transport/secrets) |
| **0500–0599** | Config, CI, qualité, framework rustycog | 0500–0502 : rétroactif ; 0503 : living Proposed / Implemented (périmètre HTTP borné) |
| **0600–0699** | Cloud / IaC / GitOps / topologie cluster | **Vague 4 living** (`Proposed` / `Unimplemented`) |

Nouveau fichier : prochain entier **libre dans sa plage**, pas `0006` pour un sujet hexagonal. Ne pas réécrire 0001–0005.

## Vague 2 — architecture actuelle (rétroactive, 2026-09-12)

Ces ADR photographient le dépôt **tel qu’il est**. `Accepted` + `Implemented` = code et handbook d’accord. Une proposition wiki / roadmap n’est pas une décision : alors `Proposed` ou section « Non décidé ici », jamais un « on devrait » déguisé.

### 0100 — Hexagone et crates

| ID | Décision (titre canonique dans le fichier) | Réalité |
|---|---|---|
| [0100](0100-services-metier-hexagonaux-rustycog.md) | Services métier = vertical slice hexagonale RustyCog | Implemented |
| [0101](0101-crates-par-couche-hexagonale.md) | Une crate par couche, responsabilités stables | Implemented |
| [0102](0102-setup-composition-root.md) | `setup` = unique composition root | Implemented |
| [0103](0103-ports-adapters-command-factory.md) | Domaine derrière ports ; commandes via factory / `GenericCommandService` | Implemented |
| [0104](0104-outbound-overrides-composition-root.md) | Overrides sortants = sac typé local au setup consommateur (`*OutboundOverrides`) | Proposed / Partial |

### 0200 — Tests

Contrat secondaire test-side : [m6 proof hardening](../contracts/20261018-m6-proof-hardening.md)
(garde de cible, oracles de commandes, causalité canary et captures ; aucune modification des statuts/Réalités ADR).

| ID | Décision | Réalité |
|---|---|---|
| [0200](0200-it-infra-reelle-rustycog-testing.md) | Real server/database IT through `rustycog-testing` | Implemented |
| [0201](0201-mocks-http-sortant-seulement.md) | WireMock / mocks = collaborateurs HTTP sortants uniquement | Implemented |
| [0202](0202-transport-opt-in-queues-desactivees.md) | Files opt-in (producteurs `queue.enabled=false`) ; Telegraph IT encore allumée | Partial |

### 0300 — Événements et autorisation

| ID | Décision | Réalité |
|---|---|---|
| [0300](0300-crates-events-contrat-sans-transport.md) | Crates `*-events` = contrat, pas le transport | Implemented |
| [0301](0301-outbox-transactionnel-rustycog.md) | Publication durable = outbox transactionnel | Partial |
| [0302](0302-authn-jwt-authz-openfga.md) | AuthN JWT plateforme ; AuthZ OpenFGA réelle en IT | Implemented |
| [0303](0303-sentinel-sync-worker-fga.md) | `sentinel-sync` = worker événements → tuples, pas un service hexagonal | Implemented |
| [0304](0304-jwt-acces-plateforme-rs256-jwks.md) | Access JWT = RS256 + kid + JWKS ; SigningProvider Transit\|PEM ; issuer par trust domain | Accepted / Partial |
| [0305](0305-account-identity-trust-domain.md) | HumanAccount ≠ Identity ; principal `(iss, sub)` ; trust platform vs org-managed | Accepted / Implemented |
| [0306](0306-hive-iam-configuration-signature.md) | Config signature org = commande synchrone Hive→IAM ; pas de secret dans les events | Accepted / Partial |
| [0307](0307-workload-identity-port.md) | WorkloadIdentity = port ; SPIFFE évalué, pas dépendance obligatoire | Accepted / Implemented |
| [0308](0308-mesh-authn-jwt.md) | Mesh/gateway AuthN JWT → principal `(iss, sub)` | Accepted / Partial |
| [0309](0309-remote-signer.md) | Remote signer = Sign / GetPublicKey ; [transport sécurisé](../contracts/remote-signer-secure-transport.md) intégré et tests ciblés verts, qualification globale restante | Accepted / Partial |
| [0310](0310-admission-epochs-budget-jwks.md) | Admission writer atomique des epochs ; budgets/réserve et quotas conservés ; calcul/capacité partiellement supersédés par 0312 le 2026-10-08 | Accepted / Partial |
| [0311](0311-crypto-privee-deleguee-aux-providers.md) | Crypto privée JWT déléguée ; PEM dev explicite ; version provider épinglée | Accepted / Implemented |
| [0312](0312-admission-jwks-par-slots-bornes.md) | Slots JWKS bornés ; réserve/atomicité conservées ; constantes ratifiées et prouvées | Accepted / Implemented |
| [0314](0314-principal-authority-through-openfga.md) | Preserve the principal's issuer in permission subjects, caches and OpenFGA projections; keep legacy platform compatibility only with provenance | Accepted / Partial |
| [0315](0315-password-totp-writer-authority.md) | Bind password and TOTP decisions to writer authority | Proposed |
| [0316](0316-password-recovery-session-liveness.md) | Revoke earlier platform access and renewal at password-recovery commit using authoritative account epochs | Accepted / Partial |
| [0317](0317-bounded-replica-session-admission.md) | Use verified PostgreSQL replicas for bounded recovery revocation | Accepted / Partial |
| [0318](0318-password-reset-delivery-coordination.md) | Coordinate password reset issuance and delivery on the IAM writer | Proposed |
| [0319](0319-reserve-iam-session-fallback-capacity.md) | Reserve IAM connection capacity for session-liveness fallback | Proposed |
| [0320](0320-password-sign-in-disablement.md) | Disable password sign-in after consecutive mismatches and restore it through verified recovery | Proposed |
| [0321](0321-private-project-materials.md) | Protect private project messages, drafts, attachments and local processing with organization custody | Proposed |
| [0324](0324-tenant-vault.md) | Bind organization records and transactions to service-proven ownership | Proposed |

**0310** : `Accepted` / `Partial`, ratification initiale le 2026-10-04 ; supersession **partielle** du calcul/capacité par **0312** effective le 2026-10-08, autres invariants conservés. **0311–0312** : `Accepted` / `Implemented`, Accept explicite de Djoé Denne le 2026-10-08 ; implémentation livrée, units + IT IAM vertes sur master selon son attestation (pas artefact CI archivé). Aucune clôture sécurité globale S-10 ni preuve E2E implicite. Prochain libre events/authz : **0313+**. Contrat historique : `.cursor/review-briefings/20261003-auth-fixes-interface-contract.md` §§14–15 ; calcul/capacité désormais régis par 0312.

**0304** : `Accepted` / `Partial`. **0305** : `Accepted` / `Implemented`. **0306** : `Accepted` / `Partial` (amendement transport 2026-09-27 ; InProcess monolithe présent dans le working tree via setter nommé ; motif sac plateforme → [0104](0104-outbound-overrides-composition-root.md) Proposed / Partial). **0307** : `Accepted` / `Implemented`. **0308–0309** : `Accepted` / `Partial` (0308, 2026-10-02 : e2e = Kind ; IT hors Kind ; isoprod = Kind. Refresh JWKS 60 s staging/prod, 2 s local/Kind/tests ; staleness max 60 s. S2S token/revoke = cert `envoy-mesh` + en-tête interne. Les mentions « pas encore codé », défaut300 et gitlink2290 sont historiques : nouvelles sources caches60/trust/transport et SDK ca2e35f publié/sélectionné existent, SDK22 purs PASS selon parent. **Pas Implemented** pour 0308–0309 : la preuve mesh/E2E reste hors de l’attestation units + IT IAM du 2026-10-08 ; admission/capacité livrées selon 0312, sans clôture sécurité globale S-10 dans ce lot. 0309 : remote HTTP digest-only + wiremock ; vendor HSM Non décidé — **pas Implemented**). 0304 complète [0302](0302-authn-jwt-authz-openfga.md) : ne SuperSède **pas** 0302 entière (AuthZ OpenFGA, Bearer, `aud` restent) — **seulement** la décision « `iss=iamrusty` unique » **à l’implémentation** (cible issuer par trust domain). Related : Account/trust [0305](0305-account-identity-trust-domain.md), config signer [0306](0306-hive-iam-configuration-signature.md).

**0313** : [outbox atomique Telegraph](0313-telegraph-notification-outbox-atomique.md), **Proposed / Implemented** ; [contrat](../contracts/telegraph-notification-outbox.md). Notification, livraison éventuelle et intention `NotificationCreated` dans la même transaction writer ; publication suspendue sur disabled/no-op. Code et preuves de reprise/SQS/OpenFGA/replay/403/200 livrés ; application39024b2 et SDKd60a88b intégrés aux branches principales (réconciliation2026-10-28). **0301 reste Accepted / Partial**, écart IAM inchangé ; sa mention Telegraph sans outbox est désormais explicitement historique. Aucun Accept implicite de0313. Prochain libre events/authz : **0314+** (la mention0313+ ci-dessus est historique).

**0314:** the lead ratified the [authorization contract](../contracts/authz-trust-domain-boundary.md)
on 2026-10-28 under user delegation, resolving the OpenFGA subject format
left open by 0305. **2026-11-21 implementation snapshot:** the selected SDK
and Hive/sentinel-sync integrate issuer-qualified authorization. A coordinated
live cutover and legacy-grant reconciliation remain unverified. Next available
events/authz number: **0319+**; the earlier numbering references are historical.

### 0400 — Services et runtimes

| ID | Décision | Réalité |
|---|---|---|
| [0400](0400-iamrusty-identite-hexagonale.md) | IAMRusty = IdP hexagonal (OAuth, tokens, pas OpenFGA) | Implemented |
| [0401](0401-manifesto-projets-composants-acl-cas.md) | Manifesto owns projects, components and SQL membership, with revision checks and transactional ACL/outbox writes. Public self-join grants Read, not Write. | Implemented |
| [0402](0402-hive-organisations.md) | Hive owns organizations, invitations and membership; invitation email delivery and external sync execution are not established by the API | Implemented |
| [0403](0403-telegraph-notifications-event-driven.md) | Telegraph = notifications event-driven, HTTP étroit | Implemented |
| [0404](0404-runtime-microservices-et-monolithe.md) | Standalone services and the prefixed `oodhive-monolith`; the current monolith also mounts Lazaret | Implemented |
| [0405](0405-readiness-crate-partagee.md) | Crate `readiness` partagée pour le health | Implemented |
| [0406](0406-crates-apparatus-p0-pas-le-host.md) | `apparatus-contracts` + KV réf. = P0 ; host/Factory hors livré — voir 0001–0005 | Partial |

Contrat correctif secondaire Hive : [coverage90-hive-corrections](../contracts/coverage90-hive-corrections.md)
(GO local du 2026-11-13 : annulation org-scopée, pagination et remplacement transactionnel des rôles).
The November 13 campaign did not change ADR status or qualify 0314 end to
end. Its scoped results are in the [campaign report](../missions/20261113-coverage90-local.md).

### 0500 — Plateforme et qualité

| ID | Décision | Réalité |
|---|---|---|
| [0500](0500-config-typee-et-compose-local.md) | Config typée `rustycog-config` + Compose local | Implemented |
| [0501](0501-qualite-fmt-clippy-sonar.md) | fmt / Clippy / Sonar comme politique de dépôt | Partial |
| [0502](0502-rustycog-framework-feature-gated.md) | rustycog = framework feature-gated (submodule), pas un service | Implemented |
| [0503](0503-http-runtime-owned-shutdown.md) | Le runtime HTTP possède et joint ses descendants avant de déclarer son arrêt terminé | Proposed / Implemented |
| [0504](0504-validation-fonctionnelle-linux-k6.md) | Validation fonctionnelle Linux avec k6, Chromium pour le navigateur et contrôle runtime séparé | Accepted / Partial |
| [0505](0505-startup-secrets-sdk-openbao.md) | Secrets de démarrage = résolution async SDK optionnelle au setup, hors loader déclaratif | Proposed / Implemented |
| [0506](0506-mutualisation-openbao-conditionnee-aux-usages.md) | N’élargir le SDK autour d’OpenBao qu’après preuve d’une abstraction récurrente utile | Proposed / Unimplemented |
| [0507](0507-ci-service-local-dag-shared-compiler-cache.md) | CI uses service-local build dependencies and a shared compiler cache | Proposed / Partial; diagnostic/canonical coverage and Sonar verified; cache throttling/reservation conflicts unresolved |
| [0508](0508-k6-scenario-registration.md) | Register standard k6 scenarios once and preserve independent campaign evidence | Proposed |
| [0509](0509-independent-web-quality.md) | Evaluate Web quality independently in the existing delivery workflow | Proposed / Partial |
| [0510](0510-web-e2e-coverage-and-contract-proof.md) | Count Web browser E2E in admitted LCOV and verify Web-backend wire contracts formally; [contract](../contracts/web-e2e-coverage-and-contract-proof.md) | Proposed / Implemented |
| [0511](0511-production-fortress-defense-in-depth-hardening.md) | Harden production trust boundaries with SAN-bound S2S mTLS, step-up proofs, formally verified tenant bulkheads, kernel-isolated plugins, client code transparency, and four-layer runtime intrusion detection. See the [isolated image contract](../contracts/production-images.md). | Proposed / Partial |

**0503** : forward, hors photographie rétroactive ; [contrat HTTP](../contracts/http-runtime-owned-shutdown.md). Propriétaire SDK et adoption Telegraph standalone/listener monolithe livrés, compatibilités port0/Extended CONNECT corrigées et revues ; correctif C-1 acquis dans ce périmètre. E1 rouge historique conservé avec ses verts ciblés ultérieurs. SDKd60a88b et application39024b2 intégrés aux branches principales ; pas d'Accept, de garantie nouvelle pour les callers legacy ou de validation qualité globale. **0504** : V1 k6 fonctionnel ratifiée sous délégation de mission1, [contrat](../contracts/k6-functional-linux.md), Partial ; socle intégré et 50 tests Linux verts, k6 version/inspect vérifiés ; HTTP et Chromium non qualifiés, missions2/3 non lancées. **0505** : SDK secrets / GitHubConnect, [contrat](../contracts/startup-secrets-sdk-openbao.md), **Proposed / Implemented** dans l’arbre validé ; SDK `93b890f` publié, 11 tests config SDK et 17 tests service Windows verts, consommation/publication oodhive [livrée et vérifiée](../missions/20261031-github-connect-openbao-results.md). Token-file explicite borné, KV v2, loader strict sans réseau ; pas de preuve CI Linux/TLS live/coffre réel, raccord ops ou Accept implicite. Next available platform ADR: **0512+**.

**0506** : opportunité conditionnelle **en veille**, **Proposed / Unimplemented** pour une éventuelle extension, distincte du KV déjà livré de 0505. [Audit de référence](../missions/20261031-openbao-lazaret-iam-reuse-audit.md) ; récurrence réelle, besoins proches et abstraction significative à démontrer ensemble. Aucun contrat/API ou module SDK nouveau décidé, aucune extraction Transit ni migration implicite ; conserver local reste une issue normale, sans calendrier ou promotion automatique.

**k6 — GO « iam go » du 2026-11-11** : [cadrage natif](../contracts/k6-native-campaign-preparation.md) et [contrat IAM](../contracts/k6-iam-native-functional.md), **Proposed**. [Tranche native sans comptes](../../ops/tests/k6/iam/README.md) implémentée, inspections hors ligne seulement ; deux identités et parcours password différés (inverse causal email/outbox/Telegraph non établi). Pas de GO réparation runtime ou suppression générale. Aucune ADR nouvelle ou modification de0504/contrats Accepted, aucun verdict live.

## Vague 3 — IAM living / IdP fédérés (0407+, hors Apparatus)

Jalon **IAM-IdP** : le template P0–P6 Apparatus ne s’applique pas. IAM reste l’IdP *plateforme* ([0400](0400-iamrusty-identite-hexagonale.md)) ; les Connect sont des *federated authenticators*. **0009** est Apparatus (gate pré-prod) — **interdit** de le réutiliser pour IAM. **Ne pas** réécrire 0100–0502.

Next available services/runtime number: **0419+**. The 0412 browser transaction
was qualified locally, not for production or HA. See 0413 below for the
current OAuthConnect and IAM rollout boundaries.

Wiki (pointeurs, pas canon) : `obsidian/AI FOR ALL/projects/iamrusty/decisions/`. Index Manifesto 0001–0008 : **hors sujet**.

| ID | Décision | Statut | Réalité |
|---|---|---|---|
| [0407](0407-contrat-authn-federee-vendor-neutral.md) | Contrat fédéré vendor-neutral ; le domaine IAM ne connaît pas GitHub/GitLab ; interface séquentielle partiellement supersédée par 0413 le2026-11-06 | Accepted | Implemented |
| [0408](0408-connecteurs-idp-services-http.md) | GitHub/GitLab Connect = services HTTP + crate contrat ; pas de factory in-process ; cible topologique partiellement supersédée par 0413 le2026-11-06 | Accepted | Implemented |
| [0409](0409-confiance-callback-oauth-idp-connect.md) | Callback/CSRF/linking = IAM ; secrets vendor + appel OAuth = connecteur ; HMAC+HTTPS | Accepted | Implemented |
| [0410](0410-migration-iam-connecteurs-idp.md) | Migration incrémentale ; routes `/api/auth/{provider}` conservées | Accepted | Implemented |
| [0411](0411-idp-provider-slug-registry-fail-closed.md) | Provider = slug typé ; catalogue = registry au boot ; admission fail-closed ; pas de hot-load ; onboarding partiellement supersédé par 0413 le2026-11-06 | Accepted | Implemented |
| [0412](0412-oauth-transaction-persistante-liee-navigateur.md) | Transaction writer liée au navigateur ; [preuve locale qualifiée2026-10-29](../contracts/20261029-auth-security-qualified-state.md), Chrome P1–P3/N1–N3 et17IT ; historiques Partial conservés, hors production/HA | Accepted | Implemented |
| [0413](0413-oauthconnect-multi-instances-profils.md) | One OAuthConnect service; [multi-instance contract](../contracts/oauthconnect-multi-instances.md). Standalone GitHubConnect and GitLabConnect were [removed from the repository](../contracts/legacy-connect-retirement.md) on 2026-11-15; live cutover and identity equivalence are not established. | Accepted | Partial |
| [0414](0414-oauth-provider-intents.md) | Separate provider Login, Signup, and Link without replacing OAuthConnect or browser-bound transactions | Proposed | Unimplemented |
| [0415](0415-iam-browser-session-proof-binding.md) | IAM-owned proof-bound browser sessions, narrow protected account adapter, and required provider factor gate; [observable contract](../contracts/iam-browser-session.md) | Proposed | Partial |
| [0416](0416-iam-browser-signup-and-link-finalization.md) | IAM-owned browser signup and explicit provider linking; [observable contract](../contracts/web-signup-account.md) | Proposed | Partial |
| [0417](0417-browser-only-platform-user-access.md) | Public platform user access is browser-only; legacy issuance and bearer admission are excluded from the browser-serving profile | Accepted | Pending deployed qualification |
| [0418](0418-retire-platform-user-bearer-authentication.md) | Retire the platform-user bearer path and compatibility fixture profile; [observable contract](../contracts/platform-user-auth-retirement.md) | Proposed | In progress |
| [0419](0419-enterprise-sign-in-bridge.md) | WorkConnect: translate LDAP and SAML to OIDC for OAuthConnect; [service contract](../contracts/work-connect.md) | Proposed | Partial |
| [0420](0420-enterprise-provisioning-authority.md) | Enterprise provisioning authority, ordered reconciliation and recovery; [contract](../contracts/enterprise-provisioning.md) | Accepted | Unimplemented |
| [0421](0421-organization-connections.md) | Organization sign-in policy, administration and admission; [contract](../contracts/organization-connections.md) | Proposed | Unimplemented |
| [0422](0422-scim-directory-pushes.md) | Conditional SCIM changes and source-scoped retry receipts; [contract](../contracts/scim.md) | Proposed | In progress |
| [0423](0423-managed-directory-decisions.md) | Managed enrollment, directory facts and current authorization decisions | Proposed | In progress |
| [0424](0424-samba-ad-qualification.md) | Samba AD directory and integrated sign-in qualification | Proposed | In progress |
| [0425](0425-account-lifecycle-responsibilities-and-erasure.md) | Account lifecycle states, community responsibilities, organization archival, and definitive content erasure; [contract](../contracts/account-lifecycle.md) | Proposed | In progress |

**0413 was accepted on 2026-11-06** after the user chose « Valider v2 et nonce
(Recommandé) » and « Email primaire seul ». The v2 authorize/complete API,
durable IAM nonce and GitHub primary-email-only behavior partially supersede
0408, 0411 and the 0407 interface. As of 2026-11-21, the OAuth/OIDC service
and IAM v2 integration have scoped local evidence. Repository retirement is
complete; the live rollout, real-provider evidence and GitLab account
continuity remain open. Rich claims and delegated actions remain deferred;
0505 remains Proposed / Implemented.

## Vague 4 — Cloud portable / cluster (0600+, hors Apparatus)

Jalon **Cloud-portable** : le template P0–P6 Apparatus ne s’applique pas. P4 ([0008](0008-apparatus-p4-k8s-isolation-outside-manifesto.md), Accepted / Implemented ; dette D-TRANSIT-TCB / D-ADMB / D-PROD) **s’insère** dans cette plateforme ; 0600/0601/0602 **ne sont pas** des ADR Apparatus et **ne SuperSèdent pas** 0008. **0009** est pris (gate pré-prod scale on demand — [0009](0009-gate-preprod-scale-on-demand-isolation-instance.md)). **0010** est pris (gate pré-prod certificat / CA — [0010](0010-gate-preprod-workload-certificate-ca.md)). **0011** est pris mais **Rejected**, proposition historique pod-par-binding ([0011](0011-apparatus-p4-pod-par-binding.md)). **0012** est pris : [Serving/KPA par binding](0012-apparatus-http-knative-par-binding.md), **Accepted le 2026-10-20 / Unimplemented**, mécanisme désigné de 0009 ; aucun Accept de 0600 n’en découle ; la supersession partielle de 0008 est **effective** (limitée à la gestion du runtime plugin). **Ne pas** utiliser 0412 (pris, transaction OAuth navigateur IAM ; prochain IAM-IdP : 0414+, 0413 pris par OAuthConnect Accepted / Partial, voir son périmètre vérifié), 0503 (CI rétro 0500). Préserver les ADR protégées 0001–0005 et les photographies rétroactives 0100–0502 ; ne pas réécrire les anciennes décisions pour faire passer une cible Proposed comme livrée. **0605** est pris (gold path Kind J3 / DNS / attach — [0605](0605-gold-path-kind-j3-dns-attach.md)). Prochain libre Apparatus : **0013+**. **0606** est pris (lab local-full Kind dédié — [0606](0606-local-full-kind-isole.md), Proposed / Partial). **0607** est pris (images source-snapshot et Zot hors Kind — [0607](0607-images-source-snapshot-registre-zot-hors-kind.md), Proposed / Partial). Prochain libre cloud/cluster : **0608+**.

Wiki (pointeurs, pas canon) : `obsidian/AI FOR ALL/projects/aiforall/decisions/0600-cloud-portable.md`, `0601-cluster-topology.md`, `0602-observabilite-portable.md`, `0603-tranche-locale.md`, `0604-j3-overlay-demo-monolith.md`, `0605-gold-path-kind.md`, `0606-local-full-kind-isole.md`. Index Manifesto 0001–0008 : **Related seulement** (P4 se loge ici), pas une fusion Apparatus.

Contrats : cloud C/0602 = `docs/platform-cloud-v1-implementation-contract.md` ; **tranche locale A+B** = `docs/platform-local-v1-implementation-contract.md` ([0603](0603-tranche-locale-deploy-kind-apparatus-lazaret.md)) ; **cas classique local (gold path)** = `docs/platform-local-gold-case-implementation-guide.md` + [0605](0605-gold-path-kind-j3-dns-attach.md) (ne SuperSède pas 0601/0604). Canon Vague 4 cible = **0600 + 0601 + 0602** ; **séquence livrable locale** = **0603** (ne SuperSède pas 0600) ; **écart J3 monolithe démo** = **0604** (ne SuperSède pas 0601) ; **0604** est pris ; **0605** est pris ; frontière du **lab local-full** = [0606](0606-local-full-kind-isole.md), Proposed / Partial, sans Accept technique implicite ni livraison cloud. **Séparation ops runtime/validation** = [`docs/contracts/ops-kind-runtime-validation-separation.md`](../contracts/ops-kind-runtime-validation-separation.md) + annexe [`ops-kind-runtime-validation-manifest.md`](../contracts/ops-kind-runtime-validation-manifest.md) — Proposed, lien secondaire sans nouvelle ADR ; précise 0606 (frontière lab) sans la consommer ni changer son Statut/Réalité.

**Raccord E2E au full existant (GO 2026-11-02)** : [contrat borné](../contracts/local-full-existing-e2e-wiring.md) — entrée `/32` attestée, témoin base-full distinct et réemploi des oracles mesh/Apparatus ; aucune nouvelle ADR, pile ou ratification implicite de 0606. Résultats live à établir, sans diminution des cas bloqués.

**Raccord OpenBao/GitHubConnect** : [contrat local/CI](../contracts/openbao-local-githubconnect-deployment.md), [mission](../missions/20261031-openbao-local-github-connect.md), [implémentation et preuves](../missions/20261101-openbao-deployment-implementation.md), **Proposed / Partial** ; consomme 0505 sous le profil local de 0606, sans nouvelle ADR ni Accept global. GO code acquis : root privé de bootstrap, Lazaret limité 8 h/expurgation/CA, GitHub borné, TLS et réseau restreint ; petit correctif HTTPS P4 autorisé séparément. Tests offline/natifs acquis, **runtime OpenBao/Kind et parcours réel non qualifiés** ; import réel toujours conditionné aux gates correspondantes.

**Activation additive sur le full existant (2026-11-03)** :
[contrat GitHub/GitLab](../contracts/local-full-github-additive-activation.md),
**Proposed / Partial**. Première tranche de composition privée et lectures
cohérentes intégrée le 2026-11-04 ; activation initiale et promotion ready non
livrées, provenance courante et postimage snapshot non qualifiées. Préimage IAM
privée conservée, activation initiale
distincte de la reprise OpenBao, références privées et UID des ressources seed
déjà ACKées ; aucune rotation, adoption par nom, activation ou qualification E2E
déduite de ce livrable documentaire. Ne modifie le Statut d'aucune ADR.

**Qualification IAM initiale et post-snapshot (2026-11-04)** :
[complément](../contracts/local-full-iam-preimage-qualification.md),
**Proposed / Unimplemented**. Reconstruction privée déterministe, UID courant et
chaîne snapshot fermée ; exception locale de lecture ciblée choisie le 2026-11-04,
raccord d'ancre et tests non admis/non livrés. Aucune activation, permission
générale ou ratification ADR déduite du document.

**Nettoyage des effets Telegraph avant E2E (2026-11-03)** :
[constat et options à arbitrer](../contracts/local-full-telegraph-e2e-inverse.md).
Les surfaces actuelles ne qualifient pas la provenance et la fermeture causale
des effets ; la garde avant signup reste active par défaut. Les registres durables
et le contexte d'événement versionné restent Proposed. Le §8 et l'amendement du
contrat E2E fixent l'exception utilisateur de rétention locale pour un seul run,
sans qualifier un inverse ou modifier le Statut d'une ADR ; noyau Ops livré le
2026-11-04 avec compléments QA hermétiques ; qualification IAM native complète
et activation non livrées, aucun départ réel.
Le témoin de lancement reste un oracle métier réellement exécuté, même rouge,
pas un simple PID, smoke ou préflight bloqué.

| ID | Décision | Statut | Réalité |
|---|---|---|---|
| [0600](0600-cloud-portable-opentofu-k8s-gitops.md) | Trois couches compose/kind/remote k8s ; OpenTofu jusqu’au cluster ; premier adapter **GKE (`gcp`)** ; **Flux** + Kustomize ; image digest commune | Proposed | Unimplemented |
| [0601](0601-cluster-trust-namespaces-standalones.md) | Unité cluster = 4+1 Deployments ; namespaces `aiforall-*` identiques ; pas ns-per-tenant | Proposed | Unimplemented |
| [0602](0602-observabilite-portable-otlp-lgtm.md) | Câble tracing+OTLP rustycog (plan A) ; LGTM/Tempo premier adaptateur cluster derrière collector/Alloy (plan B) ; W3C `traceparent` | Proposed | Unimplemented |
| [0603](0603-tranche-locale-deploy-kind-apparatus-lazaret.md) | Première tranche livrable = locale A+B (`ops/deploy/` + `ops/cloud/opentofu/`) ; preuve Apparatus↔Lazaret en manifests ; pas GKE ni 0602 | Proposed | Partial |
| [0604](0604-j3-overlay-demo-monolith-kind-invoke.md) | Overlay kind démo non canon : `oodhive-monolith` ; résultat invoke J3 historique, validation root actuelle manquante ; pas SuperSède 0601 | Proposed | Partial |
| [0605](0605-gold-path-kind-j3-dns-attach.md) | Gold path J3 HTTP200 historique ; DNS Service=Pod ; attach writer managed ; validation root actuelle manquante | Proposed | Partial |
| [0606](0606-local-full-kind-isole.md) | Lab local-full Kind dédié 1+2 ; namespaces isolés, dépendances/états in-cluster ; legacy préservé ; source/offline seulement | Proposed | Partial |
| [0607](0607-images-source-snapshot-registre-zot-hors-kind.md) | Builds locaux depuis snapshot/SDK courant, caches préservés ; Zot hors Kind et distribution OCI proposés, non qualifiés ; release/cloud gated | Proposed | Partial |
| [0608](0608-recreer-local-full-pour-oauthconnect.md) | Full reconstruit, OAuthConnect prêt et HTTPS vérifié ; exception ingress manuelle, navigateur complet non qualifié ; ni convergence prod ni migration | Proposed | Partial |
| [0609](0609-local-full-declaratif-helm-compose-just.md) | Photographie déclarative historique ; implémentation legacy retirée le 10 novembre, parcours actif 0610 | Proposed | Partial |
| [0610](0610-kind-local-natif-rebuild-donnees-conservees.md) | Cycle réel Linux/Kind, 13 disponibles et HTTPS 200 après corrections/reprises explicites ; pas de bootstrap sans intervention ou qualification métier globale | Proposed | Partial |
| [0611](0611-openbao-neuf-raft-pvc-sans-conversion-du-coffre-existant.md) | Bao TLS/Raft/Shamir1/1 : bootstrap/root révoqué/token8h et unseal après restart observés ; reprise/persistance non exhaustives | Proposed | Partial |
| [0612](0612-production-availability-ddos-and-fail-closed-resilience.md) | Protect production availability against DDoS and fail-closed cascading outages with Edge Anycast scrubbing, per-service `PgBouncer` SQL budgets, and multi-AZ HA for fail-closed dependencies | Proposed | Partial |

**0608 — réorientation locale du 2026-11-08** : [contrat borné](../contracts/local-full-oauthconnect-recreation.md). Reconstruction du seul full, pas du legacy ; neuf images réutilisées par chargement Kind explicite, PKI complète courante, nouveau bail v2 et profil `--oauth-connect`. Suivi du 9 novembre : 18 Deployments prêts, HTTPS vérifié après exception ingress manuelle autorisée ; navigateur complet NOT RUN. Autorisation d'agir distincte de l'Accept. Prochain libre cloud/cluster : **0609+** (l'indication 0608+ ci-dessus est historique).

**0609 — historique de la migration du 9 novembre** : [contrat v1.7](../contracts/ops-local-full-declarative-iac.md). **Implémentation legacy retirée le 10 novembre, base `37d530d`** ; chemins/prescriptions/gates conservés comme histoire, pas comme parcours encore actif. 0610 et son contrat remplacent ce parcours ; **Proposed** maintenu, pas d'Accept/rejet/supersede formel ajouté.

**0610 — historique du cadrage, avant raccord final du 10 novembre** : [contrat v1.4 amendé, §5.3–5.4](../contracts/kind-local-native-launcher.md). Remplace la parité de lancement v1.7 de 0609 pour ce mandat, sans supersession d'une Accepted : tools natifs, suppression des protocoles maison, conservation des nœuds/PVC par défaut et reset destructif du seul lab explicite. **Partial à cette étape** : preuves Build offline/client Redis TLS Windows/PKI et chart/CLI Bao ; PG **4 objets + 2 init indépendants**, Redis **4 objets**, defaults false. Infra PG **PASS statique / INCONCLUSIVE runtime**. Redis : [FAIL historique IR-1](../../.cursor/review-briefings/20261110-infra-native-redis-result.md) conservé, correctif **`protected-mode no`**, **9 PASS / 0 SKIP en 0,743 s Helm offline + lint strict**, [IR-1 CLOSED statique](../../.cursor/review-briefings/20261110-infra-native-redis-ir1-closed.md). Ces preuves gardent leur portée datée, pas une qualification du raccord ultérieur.

**0610/0611 — historique du raccord en code avant cycle réel** : [contrat lanceur §5.5](../contracts/kind-local-native-launcher.md). Syntaxe PS5.1, lint/rendus Helm et dry-runs seuls étaient alors acquis ; les « NOT RUN » de cette étape ne décrivent pas le cycle ultérieur. Le retrait legacy et ses deux helpers conservés restent distincts de la qualification live.

**0610/0611 — photographie courante, cycle opérateur réel du 10 novembre** : [rapport et commandes](../missions/20261110-kind-local-operator-cycle.md), 11 images Linux/Kind et **13 disponibles**, puis stop/start des mêmes nœuds, unseal Bao et recréation manuelle des queues volatiles après absence constatée ; HTTPS edge **200 avant/après**. Calico (`bd1fb33`/réparation manuelle) et inputs privés ont nécessité des reprises : **pas de bootstrap sans intervention**, stop Exited137, pas de messages SQS conservés ou d'audit exhaustif des données malgré mêmes PVC/FGA constatés. Keepalive trois nœuds demandé, forwards fermés ; **Proposed / Partial**, pas de qualification métier globale ou nouvelle décision de persistance. Vérification indépendante finale **PASS borné** ([preuve parent](../../.cursor/review-briefings/20261110-operator-cycle-infra-result.md)), sans élargir les limites.

**0610 — I/O FGA bornées aux pins** : [§5.4 du contrat](../contracts/kind-local-native-launcher.md). Logs Kubernetes 1.32.2 complets, un seul JSON strict et typé ou arrêt ; aucune séparation stdout/stderr conteneur garantie. Caller `InitializeEmpty`, inspection readonly recréable, mutateur/CM create-only et collision refusée ; pas de gate alpha/wrapper/upgrade ou qualification live ajoutée. **Proposed / Partial** inchangé.

**0610 — retrait effectif du Python Ops, base `37d530d`** : [§6 courant](../contracts/kind-local-native-launcher.md), legacy retiré/4 payloads utiles préservés ; Python suivi `ops/deploy` + `ops/scripts` **27→2 fichiers, 7134→2392 lignes, 308→97 defs**. `local_full_target.py` et `bootstrap_local_kind.py` restent pour common/k6, hors lanceur natif ; ancienne façade/chart/profils/registre applicatif/PKI supprimés, P4 intact. Preuves existantes et erreur de seam conservées, oracle natif conservé **1 SKIP**, **aucune suite globale GREEN ni nouveau test/live revendiqué** ; correctness fresh PASS statique borné, **Proposed / Partial**, intégration/publication du retrait encore au parent.

**0611 — historique offline avant cycle réel** : [contrat v1.2](../contracts/kind-local-openbao-bootstrap.md), anciennes preuves Helm/stub CLI et [sécurité statique](../../.cursor/review-briefings/20261110T1354Z-security-native-openbao-cli-5199613.md) conservées à leur portée. Le bootstrap/unseal réel ultérieur est distingué au §7 du contrat ; choix Shamir1/1 inchangé, pas d'auto-unseal statique/KMS ou d'Accept implicite.

**0612 — availability, DDoS, and fail-closed resilience (2026-12-28):** captures the production availability triptych (Edge Anycast scrubbing + hidden origin + adaptive JA4/ASN L7 filtering, per-service transaction-mode `PgBouncer` + PostgreSQL execution timeouts compatible with `tenant-vault`'s `set_config(..., true)` local RLS, and multi-AZ HA + Kubernetes quotas/PDBs for every fail-closed dependency). Next available cloud/cluster ADR: **0613+**.

0601 **ferme** le Non décidé 0404 « 1 vs 4 Deployments » sans éditer 0404. 0602 **ferme** Q3 0600 (câble apps vs premier adaptateur cluster LGTM/Tempo) **sans** SuperSéder 0600. 0603 **enregistre** la séquence locale-first **sans** SuperSéder 0600/0601. 0604 **enregistre** l’écart J3 (overlay monolithe démo) **sans** SuperSéder 0601. 0605 **ferme** le gold path local Kind (J3 / DNS operator / attach writer) **sans** SuperSéder 0601 ni 0604. Grafana n’est **pas** dans le SDK Rust. 0500 (liste Compose stale vs `docker-compose.yml` actuel) : écart **cité** dans 0600/0601, **pas corrigé** dans la photographie Accepted.

## Comment en ajouter une

1. Copier [template.md](template.md) → `NNNN-verbe-court.md` dans la **plage** du sujet (pas le prochain entier global).
2. Remplir Contexte / Décision / Conséquences / Alternatives. Lier les notes wiki et, si ça en remplace une, l’ADR superédée.
3. Ajouter la ligne dans ce README et, pour Apparatus, dans l’index wiki Manifesto.
4. Ouvrir une PR. **Accepted** seulement après accord explicite sur le texte final, pas parce qu’une note wiki le cite.

## Hors vague 1 (pas d’ADR tant que le jalon n’ouvre pas)

| Sujet | Quand |
|---|---|
| Génération, lease, fencing du contrôleur | ADR-0006 Accepted (2026-09-12) |
| Pipeline Git → OCI, builders, registry | ADR-0008 Accepted (2026-09-20) |
| Host UI, origines iframe, MessageChannel | Avant P5 |
| Moteur d’isolation (ADR-0008) ; CPU / budget numériques (`APP-06`) | Moteur tranché 2026-09-20 ; CPU/budget numériques encore ouverts |
| Politique catalogue / publishers (`APP-02`) | Avant soumissions tierces |
| Révocation : drain/destruction des bindings déjà `ready` | Avant P4/P6 ; le refus de nouvelles opérations est déjà fixé par ADR-0005 |
