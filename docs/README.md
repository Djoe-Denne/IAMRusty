# oodhive handbook

## Company setup and recovery

- **Owners:** [Create an organization, choose a key and register your KMS](functional/organisation.md).
  [Rotate the key](functional/organisation.md#rotate-a-key) or
  [recover after an outage](functional/organisation.md#suspend-access-or-recover-from-a-problem).
- **Administrators:** [Set up work sign-in](functional/work-sign-in.md#manage-a-connection),
  [synchronize a directory](functional/work-sign-in.md#synchronization-and-provider-limits)
  and [check a departure or return](functional/work-sign-in.md#check-a-departure-or-return).
- **Members:** [Sign in or link an existing account](functional/work-sign-in.md)
  or [continue when your work session is unavailable](functional/work-sign-in.md#when-sign-in-stops).
  [Personal password recovery](functional/identite.md#your-oodhive-password) is separate.
- **Developers and operators:** [Configure service identities, OpenBao and key rotation](guides/enterprise-setup.md).
  [Choose a sign-in path](guides/enterprise-setup.md#choose-a-sign-in-path),
  [check the Samba AD profile](services/work-connect.md#diagnose-a-failed-samba-connection)
  and [integrate protected messages and summaries](services/manifesto.md#private-project-materials).
  See the [contracts](contracts/README.md) and [tested scope](contracts/enterprise-delivery.md)
  for protocol details and provider limits.

## Commencer ici

### Authentification fédérée, clés et transport

- [Guide pédagogique IAM/OAuthConnect : clés, JWKS, rotation et TLS](guides/iam-oauthconnect-securite-clefs-jwks-tls.md) — des notions de signature aux responsabilités et chemins de code, avec limites explicites.
- [Atlas des schémas OAuth/OIDC](diagrams/README.md) — sources versionnées, rendus HTML/SVG horsligne et photographies historiques des vues Canvas.
- [Sources et vérifications du guide](guides/iam-oauthconnect-securite-sources.md) — code, ADR et normes primaires ; aucune supposition sur les secrets d'un déploiement.
- [Raccord IAM qualifié localement](missions/20261108-iam-oauthconnect-v2-results.md) — 325 unités et 80 IT ; fournisseurs réels et bascule non qualifiés par ces suites.

| Besoin | Page |
|---|---|
| Atlas visuel (C4, runtime, AuthZ, Apparatus) | [architecture/README.md](architecture/README.md) |
| Carte des services, ports, préfixes | [platform/overview.md](platform/overview.md) |
| Compose, monolith, `/ready` | [platform/runtime.md](platform/runtime.md) |
| Browser admission and historical JWT configuration | [platform/authn-jwt.md](platform/authn-jwt.md) |
| OpenFGA et `RouteBuilder` | [platform/authz-openfga.md](platform/authz-openfga.md) |
| Files SQS, outbox, sentinel-sync | [platform/events-outbox.md](platform/events-outbox.md) |
| Sections TOML et préfixes env | [platform/config-cheatsheet.md](platform/config-cheatsheet.md) |

## Implémenter

- [platform-local-gold-case-implementation-guide.md](platform-local-gold-case-implementation-guide.md) — cas classique local (signup → projet → KV → pod), sans seed SQL
- [platform-local-prod-mimic-implementation-guide.md](platform-local-prod-mimic-implementation-guide.md) — prompt session : zot ACL, OpenBao Kubernetes auth, catalogue Bearer (pas une ADR)
- [gold-path-kind-plugin-crashloop.md](gold-path-kind-plugin-crashloop.md) — marqueur CrashLoop pod gold Kind (pas une ADR)
- [guides/nouveau-service.md](guides/nouveau-service.md) — checklist plateforme (au-delà de Manifesto)
- [guides/jwt-consommateur.md](guides/jwt-consommateur.md) — recette `[auth.jwt]` + tests
- [guides/permissions.md](guides/permissions.md) — UUID profond vs `with_permission_on_param`
- [guides/tests-integration.md](guides/tests-integration.md) — harness, OpenFGA réel, fixtures
- [guides/ci-test-framework-and-artifacts.md](guides/ci-test-framework-and-artifacts.md) — custom CI/k6 test orchestration framework, LPT sharding, 3-shard Kind E2E, and attested artifact retrieval/verification
- [guides/ci-cache-and-service-lanes.md](guides/ci-cache-and-service-lanes.md) — `sccache` GHA v2 protocol, `.github/ci/inventory.json` service registration, and selective PR scopes
- [guides/livrables-durables-et-worktrees.md](guides/livrables-durables-et-worktrees.md) — publier les livrables réutilisables des worktrees, sans les données temporaires

## Campagnes et limites de preuve

- [Documentation et ingestion de la session OAuthConnect/IAM](missions/20261108-oauth-documentation-wiki.md) — couverture des sessions, schémas durables et statut des contrôles documentaires.

- [État qualifié de l'authentification](contracts/20261029-auth-security-qualified-state.md) — portée locale et limites production/HA/HSM
- [Publication et réconciliation des livrables](missions/20261029-auth-security-publication.md) — intégration des worktrees, alternatives écartées et traces restant locales
- [Conclusions des revues finales](reviews/20261029-auth-security-final-evidence.md) — sécurité et recevabilité des preuves, sans logs ni secrets
- [Propositions AuthZ conservées](reviews/20261029-authz-proposals-carried-forward.md) — deux précisions historiques préservées sans modifier les décisions ratifiées
- [Revue de conservation des worktrees](reviews/20261029-worktree-consolidation.md) — comparaison des livraisons, corrections finales conservées et limites des preuves
- [Trois missions k6 proposées](missions/20261029-k6-recherche-et-enchainement.md) — préparation uniquement, pas campagne exécutée

## Parcours métier

- [Work sign-in](functional/work-sign-in.md) — login, signup, account linking,
  group access and [operator setup](services/work-connect.md).

- [Accounts, passwords and recovery](functional/identite.md) — IAM
- [Organizations and project protection](functional/organisation.md) — Hive
- [functional/projet.md](functional/projet.md) — Manifesto
- [functional/notifications.md](functional/notifications.md) — Telegraph
- [functional/autorisation.md](functional/autorisation.md) — modèle FGA + contrats red-team

## Fiches service

- [services/iamrusty.md](services/iamrusty.md)
- [services/hive.md](services/hive.md)
- [services/manifesto.md](services/manifesto.md)
- [services/work-connect.md](services/work-connect.md)
- [services/telegraph.md](services/telegraph.md)
- [services/sentinel-sync.md](services/sentinel-sync.md)
- [services/monolith.md](services/monolith.md)

## Déjà ailleurs (ne pas dupliquer)

- Guides crates RustyCog : [`.agents/skills/rustycog/`](../.agents/skills/rustycog/)
- Guides IAM détaillés : [`services/IAMRusty/docs/`](../services/IAMRusty/docs/)
- Guides Manifesto hexagonaux : [`services/Manifesto/docs/`](../services/Manifesto/docs/)
- Scénarios QA identité : [`services/IAMRusty/qa/scenarii/`](../services/IAMRusty/qa/scenarii/)
- Reviews d’architecture août 2026 : [`docs/reviews/`](reviews/)
- ADR Project Service (historique) : [`docs/project/Archi.md`](project/Archi.md)
- ADR Apparatus (Accepted ; implémentation future) : [`docs/adr/README.md`](adr/README.md)
- Hook `cargo fmt` : [`docs/CARGO_FMT_PRE_COMMIT.md`](CARGO_FMT_PRE_COMMIT.md)
