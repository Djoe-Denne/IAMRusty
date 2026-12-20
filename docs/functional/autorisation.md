# Autorisation (langage produit) et contrats de sécurité

Modèle technique : [../platform/authz-openfga.md](../platform/authz-openfga.md). Audits défensifs du 2026-08-31 : `obsidian/AI FOR ALL/projects/*/red-team-*-2026-08-31.md`. Les P0/P1 listés ici sont les **contrats à ne pas réouvrir** (commit `5707f9e` et suivants).

## Qui peut quoi

### Organisation (Hive)

| Action | Qui (relation FGA) |
|---|---|
| Chercher des orgs publiques | Anonyme |
| Lire une org | `viewer`+ (membre ou plus) |
| Change members, invitations or ordinary sync jobs | `member`+ (`write`) |
| Admin org, liens externes, delete | `admin` / `owner` |
| Administer protection, work connections or managed enrollment | Current `admin` / `owner`, subject to the operation's additional checks |

Défaut de visibilité : **Private**. Un `Write` métier ne crée pas un admin FGA.

For a managed organization, evaluate the current issuer-qualified account
and [confirmed group rules](work-sign-in.md#grant-access-from-groups).
Dropping one rule leaves independent grants intact. A confirmed person
withdrawal blocks even direct grants in the affected organization. A
[key withdrawal](organisation.md#suspend-access-or-recover-from-a-problem)
blocks protected data for everyone there while preserving recovery controls.
Neither action deletes a personal account.

### Projet (Manifesto)

| Action | Qui |
|---|---|
| Lister / lire un projet public | Anonyme via `user:*` |
| Lire un projet non public | `viewer`+ |
| Éditer le projet | `member`+ (`write`) |
| Publier / archiver / composants / membres | `admin`+ |
| Supprimer le projet | `owner` |

Composants : les routes HTTP checkent le **projet** (param `project_id`), pas `project:{component_id}`.

### Notification (Telegraph)

Seul le `recipient` a `read`/`write`/`administer`/`own`.

### Identité (IAM)

Pas d’OpenFGA. Les routes sensibles sont `.authenticated()` + rate limit. IAM n’écrit pas de tuples org/projet.

## Contrats red-team (fermés)

**P0**

1. Objet FGA = paramètre de ressource (`with_permission_on_param`), pas « dernier UUID du path » dès qu’il y a un UUID imbriqué.
2. IAM signup cannot attach a password to an existing account. Work account
   linking requires explicit confirmation and provider proof. A verified
   email alone cannot establish the association.
3. Hive : `Write` ≠ promotion `admin` FGA.
4. Manifesto resolves the actual owner and checks current authority before
   admitting an organization operation.

**P1**

- [Browser sessions](../adr/0417-browser-only-platform-user-access.md) require
  a fresh operation proof and preserve the principal's issuer and subject.
  Password reset invalidates earlier sessions. Authentication is rate-limited.
- GET org Hive authentifié ; jeton d’invitation non loggé / non renvoyé.
- AuthZ métier Manifesto sur get/member/revoke ; translator visibilité / delete.

**Toujours vrai (ne pas « corriger »)**

- [Argon2id and independent HMAC verification](../contracts/password-verifier.md),
  fail-closed authorization and writer checks.
- Tests qui *seedent* `organization:{user_id}` sont des régressions, pas une baseline.

## Confused deputy

`sentinel-sync` fait confiance au **payload d’événement**. Un event `admin` non authentifié ne doit plus promouvoir `administer`. Tout nouveau translator doit mapper des permissions explicites, jamais « le champ owner_id du JSON client ».
