---
title: "IAMRusty — décisions vivantes (IdP fédérés)"
category: decisions
tags: [architecture, iam, oauth, visibility/internal]
status: accepted
feature_status: partial
summary: >-
  Hub IAM : transactions0412 Implemented, OAuthConnect0413 Accepted/Partial et supersession partielle ; code local v2 qualifié, fournisseurs et bascule restent externes.
created: 2026-09-20T16:15:00Z
updated: 2026-11-08
sources:
  - docs/adr/README.md
  - docs/adr/0407-contrat-authn-federee-vendor-neutral.md
  - docs/adr/0408-connecteurs-idp-services-http.md
  - docs/adr/0409-confiance-callback-oauth-idp-connect.md
  - docs/adr/0410-migration-iam-connecteurs-idp.md
  - docs/adr/0411-idp-provider-slug-registry-fail-closed.md
  - docs/adr/0412-oauth-transaction-persistante-liee-navigateur.md
  - docs/adr/0413-oauthconnect-multi-instances-profils.md
  - docs/missions/20261108-iam-oauthconnect-v2-results.md
provenance:
  extracted: 0.90
  inferred: 0.08
  ambiguous: 0.02
---

# IAMRusty — décisions vivantes

## Web sign-in proposal — 2026-12-05

ADR-0415 (`docs/adr/0415-iam-browser-session-proof-binding.md`) is
**Proposed / Partial**, with observable cases in
`docs/contracts/iam-browser-session.md`. It selects an IAM-owned browser
adapter, fresh proof-of-possession on session use/renewal, one real protected
account read and server-side required provider-factor enforcement. It does not
ratify a decision, introduce another authentication service or claim browser,
GitHub-MFA or deployed-edge qualification. The repository ADR is the canon.

## État courant : supersession partielle

[[projects/iamrusty/decisions/0413-oauthconnect-multi-instances]] est **Accepted / Partial** : service OAuthConnect multi-instances et opérations authorize/complete v2, puis raccord IAM local325unités+80IT. Elle modifie partiellement le contrat/topologie/onboarding0407/0408/0411, pas leur responsabilité HTTP ni les UUID/liens IAM. Les anciens services restent dans les sources ; aucun cutover n'est annoncé. ADR0412 est désormais **Accepted / Implemented** pour le périmètre qualifié, sans transformer des E2E non exécutés en PASS.

Les mentions Partial de0412 ci-dessous sont la photographie d'octobre, conservée comme historique. Canon complet : `docs/adr/`, contrats dans `docs/contracts/`, code pour la réalité.

Canon : `docs/adr/0407`–`0411`. Jalon **IAM-IdP** (hors Apparatus). Statut **Accepted**. Réalité **Implemented** : IAM parle aux vendors via Connect HMAC S2S ; `Provider` = slug registry (0411). Pas de HuggingFaceConnect, pas de nest monolith.

Canon additionnel : `docs/adr/0412-oauth-transaction-persistante-liee-navigateur.md`, **Accepted / Partial** : transaction OAuth liée au navigateur, ratifiée le 2026-10-03 ; units + IT IAM vertes sur master attestées par l’utilisateur le 2026-10-08 (pas artefact CI archivé), E2E finale exact-route/Envoy restante.

Binaires dans le workspace depuis `b634413` (`services/GitHubConnect/`, `services/GitLabConnect/`). `66a232c` : le flux OAuth démarre sur `/login` (plus `/start`) ; connecteur incomplet ou slug hors registry = fail-closed. Voir [[journal/2026-09-27]].

Ne pas confondre avec [[projects/aiforall/decisions/index|vague 2 rétroactive]] (`0100`–`0502`) ni [[projects/manifesto/decisions/index|vague 1 Apparatus]] (`0001`–`0008`).

| ADR | Décision | Note |
|---|---|---|
| [[projects/iamrusty/decisions/0407-contrat-federe]] | Contrat vendor-neutral | complète le trou catalogue de [[projects/aiforall/decisions/0400-services-runtime]] / ADR-0400 |
| [[projects/iamrusty/decisions/0408-connecteurs-http]] | Services Connect, pas factory in-process | superède la *cible* du skill d’extension IAM |
| [[projects/iamrusty/decisions/0409-confiance-oauth]] | Callback/CSRF IAM ; secrets vendor sur le connecteur | |
| [[projects/iamrusty/decisions/0410-migration]] | Extraction incrémentale, UX inchangée | |
| [[projects/iamrusty/decisions/0411-slug-registry]] | Slug typé + registry boot fail-closed | plus d’enum GH/GL ; hot-load non |
| [[projects/iamrusty/decisions/0412-oauth-transaction-browser-binding]] | Transaction OAuth writer + liaison navigateur + PKCE supporté | Accepted / Partial ; units + IT vertes attestées le 2026-10-08, E2E finale exact-route/Envoy restante |

## Related

- [[projects/iamrusty/iamrusty]]
- [[projects/iamrusty/concepts/oauth-provider-linking]]
- [[projects/iamrusty/concepts/oauth-state-and-csrf-protection]]
- [[projects/iamrusty/skills/extending-iamrusty-with-oauth-providers]]
- [[journal/2026-09-20]]
- [[journal/2026-09-27]]
- [[journal/2026-09-22]]
- [[projects/aiforall/decisions/0304-access-jwt-trust]]
