---
title: >-
  Tester avec k6 — IaC et fixtures d'abord
category: skills
tags: [testing, ops, security]
sources:
  - projects/aiforall/references/session-workconnect-s01-20261218.md
  - projects/aiforall/references/session-workconnect-ldap-20261219.md
  - docs/contracts/k6-scenario-registration.md
  - ops/tests/k6/ci/README.md
  - .agents/skills/aiforall-k6/SKILL.md
  - .agents/skills/aiforall-k6/references/native-campaign.md
  - ops/tests/k6/native/README.md
  - docs/missions/20261112-k6-three-native-results.md
  - docs/history/iac-k6-qa-20261112/README.md
summary: >-
  Qualify a hosted k6 journey with real API fixtures, separate browser and writer evidence, and scoped cleanup. Diagnose missing projections and LDAP returns.
provenance:
  extracted: 0.98
  inferred: 0.02
  ambiguous: 0.0
created: 2026-11-12
updated: 2026-12-19
---

# k6 : IaC et fixtures d'abord

Use the [hosted runbook](https://github.com/Djoe-Denne/IAMRusty/blob/c4916e8a/ops/tests/k6/ci/README.md) for a full campaign. The native Windows launcher described below was retired. A direct run on a prepared Linux target proves only the selected case.

## Diagnose a hosted enterprise sign-in

1. Bind the PR head, base and merge snapshot to one CI producer attempt. S01 required the IAMRusty, OAuthConnect, Ext Authz, Monolith and Web bundles. If the inventory differs from `master`, use the documented PR-branch dispatch. Keep the revision fixed through the freshness check.
2. Before diagnosing a denied read, find the exact organization event on Hive's writer. Check `published`, then the matching completed Sentinel Sync receipt. A missing publication and an OpenFGA denial require different investigations. Prefer these observations to a fixed delay.
3. Distinguish the pilot from the [[projects/aiforall/concepts/enterprise-ldap-sign-in|IAM journey]]. The pilot has a different issuer, callback and pod role. Check the directory form binding, native POST, Origin, HTTP status, returned code, IAM callback and settings landing independently. Keep raw credentials, headers, URLs and proofs out of reports.
4. On failure, inspect the case in `processes.json`. A callback status of `0` means no response was observed. In S01 a directory `503` with an empty bridge proof store pointed upstream of IAM. Compare the OpenLDAP ingress selectors with the **actual** bridge pod labels. The fix admitted `work-connect` and `work-orion` only for that run, namespace and LDAPS port.
5. Accept a case only with the declared check and request counts, its own browser receipt where applicable, writer correlation, restoration and cleanup. The [[projects/aiforall/references/session-workconnect-s01-20261218|S01 record]] shows why passing a bridge pilot or a simulated browser check is insufficient.

### When a targeted CI retry invalidates packaging

The latest producer attempt must contain all five matching bundles. A targeted retry can turn CI green without republishing them. Dispatch is not acquisition. Keep the attempt fixed through qualification. If admission fails before execution, record zero scenarios, then obtain a complete producer set. Never mix attempts. Report the packaging attempt separately from the final CI verdict.

For browser refusals, observe the exact POST after [requestfinished](https://grafana.com/docs/k6/latest/javascript-api/k6-browser/page/on/). Check browser return, response count, HTTP status, parseable envelope, exact reason and absence of a session separately. Do not resubmit to collect evidence or publish the payload. A projection receipt is not a permission check: exercise both an allowed read and a denied write. Reconcile directory fixture state even if the mutation acknowledgement was lost.

See [[projects/aiforall/references/session-workconnect-ldap-20261219|PR #142: failed attempts and final producer provenance]] and [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI flakiness root causes and Sonar remediation (PR #149)]].

### Avoid single-IP rate-limit and fallback-lane flakiness

- All hosted Kind k6 scenarios share one source IP (`127.0.0.1` via Envoy). Keep `BrowserHttpContext::charge` (`browser_challenge_limit`) and `AuthRateLimitConfig` (`source_limit`) bounded in production, and raise only the disposable CI profile (`ops/tests/k6/ci/config/iam.toml.in`) while keeping `account_limit` and `disabled = false` intact.
- Pace established-session operations in every browser helper (`browser-session.js` and `browser-oauth.js`) by `50 ms` to stay outside `ext-authz`'s `25 ms` reserved fallback spacing.
- Transport refusal, revoked-MFA, and logout observations from k6 VUs to `handleSummary` through bounded `Gauge` metrics (`observationGauges` / `observationSummary`), never VU module globals.

## Historical Windows campaign (November 2026)

The following sections describe that earlier three-scenario campaign and its evidence limits. See [[projects/aiforall/concepts/k6-functional-linux]] and [[projects/aiforall/concepts/runtime-validation-separation]] for the execution boundaries.

## Répartir les responsabilités

- **Chart** : workloads, Services, montages, probes, ressources et selectors.
  Helm rend les objets ; pas de deuxième déployeur de specs en Python/PowerShell.
- **Parent natif** : sources privées, autorité de cible, reçus UID/OID,
  préimages/restauration SAN, données d'observation, processus et nettoyage.
- **JS k6** : stimuli et assertions produit ; ni Kubernetes privilégié,
  provisioning ou secrets opérateur. Une VU/itération par cas fonctionnel.
- **IdP Python** : protocole fournisseur derrière le vrai OAuthConnect v2 ;
  pas un faux IAM, un JWT fabriqué ou un connecteur simulé à la place du réel.

## Alimentation de bout en bout

Le JSON privé hors Git fournit dossier opérateur, kubeconfig, outils absolus
épinglés et images explicites. Les inputs complets IAM/Envoy/PKI sont réutilisés
sans modifier les originaux. `prepare` observe la cible et dérive run ID,
configuration DB dédiée, HMAC/client propres au run, certificats courts,
rendu Helm, contexte public fermé `target.json` et empreintes.

`prepare` ne crée ni workload, DB ou confiance CA, mais ce n'est **pas** une
commande sans accès au lab. `run` revalide les empreintes et crée la DB
`k6_<run>`, puis 8 Secrets et 10 objets du chart. IAM initialise son schéma.
Le navigateur crée ensuite le compte par inscription OAuth/complétion, refait
un login puis un relink authentifié. L'identité est liée au run ; pas de seed SQL
qui court-circuite le parcours qu'on prétend tester.

La slice a ses IAM/OAuthConnect/Envoy/IdP ; Postgres, ext-authz/OpenFGA et autres
backings restent partagés. Une DB éphémère **n'isole pas les queues/mails**.
Avant password/refresh ou un nouveau parcours, définir effets aval et inverse
sûr : supprimer user/outbox n'annule pas une notification déjà émise.
Voir [[projects/aiforall/concepts/qa-proportionate-proof]].

## Exécuter sans transformer les prérequis en scénario

- Windows x64 non élevé, lab autorisé déjà disponible ; images et outils déjà
  présents. La campagne ne démarre, ne répare et n'arrête pas le lab.
- CA publique prétrustée durablement dans CurrentUser\Root, hors timer des
  forwards et hors cleanup ; Chromium complet avec manifeste/fichiers compagnons.
- IAM `https://127.0.0.1:18443`, IdP navigateur `https://localhost:18445` :
  deux hosts isolent le cookie racine, deux ports seuls non.
- `prepare` dans un dossier neuf privé → `run` sous accord DDL exclusif →
  `clean` pour reprendre une fermeture interrompue, jamais rejouer le même run.

Les JS reçoivent un environnement fermé et le contexte public validé du parent.
Un input natif absent ne justifie pas de tomber sur le fallback legacy HTTP.
Conserver le tag `group` pour les checks nommés, et vérifier les cookies du
contexte avec domaine/Path/attributs explicites. Le cookie HTTPS réel est
`__Host-iam-oauth-browser`, Path=/, Secure, HttpOnly et SameSite=Lax.

## Prouver puis fermer

Un PASS exige santé2 checks, trois phases SAN2 chacune et OAuth26 : **34**.
Le parent corrèle SAN+1, même incarnation Envoy/restauration, IAM+7,
ext-authz+4, fournisseur/PKCE+3, users+1/outbox+0 et zéro erreur transport.
Exit nul, mocks ou `k6 inspect` ne suffisent pas.

Restaurer le bon SAN et vérifier le retour avant suppression ; arrêter les
writers puis DROP DB avec reçu OID/zéro connexion sous exclusivité DDL.
Contrôle OID puis DROP par nom restent non atomiques. DELETE Kubernetes porte
une précondition UID ; joindre forwards et processus. Un échec de restauration
reste explicite, pas effacé par une suppression des preuves.

Ne publier que projections allowlistées et empreintes des sources exécutées.
Jamais de zip récursif du dossier ayant contenu configurations, cookies,
queries OAuth ou clés. Preuve 54a19ba ; le retrait de constante fc5e29b et les
skills/profils suivants n'ont pas rejoué l'E2E. CI/legacy reportés. Provenance :
[[projects/aiforall/references/session-iac-k6-qa-20261112]].
