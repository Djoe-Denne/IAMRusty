# Parcours projet (Manifesto)

Manifesto gère projets, composants attachés, et membership projet. Préfixe `/manifesto`. Compose : 8083.

## Lifecycles

- Projet : `draft → active → archived`
- Composant : `pending → configured → active → disabled`

Champs projet : ownership, visibilité, flags de collaboration, classification des données.

`private` is the default. An `internal` organization project can be read by
organization members. Membership alone does not grant access to private
projects. A live `public` project can be read anonymously. You can join an
active public project without belonging to an organization. The stored
`external_collaboration_enabled` flag confers no permissions.

## Protected organization projects

First [verify the organization's key](organisation.md#register-and-verify-the-key).
In the project creation request, specify the organization as owner and use
`private` or `internal` visibility. The [request example](../guides/enterprise-setup.md#integrate-the-browser-operations)
shows the organization UUID and project fields. The project creator gets
owner access. Saving a protected organization project as `public` is refused.
Publishing changes its lifecycle; it cannot make protected text public.

Reopen the project and check its name and description. Each revision depends
on the organization's key. If a save was interrupted, first check whether
the requested change is already present. If the key is unavailable, contact
the [organization administrator](organisation.md#suspend-access-or-recover-from-a-problem).
Personal projects are outside this key's scope.

The [private project API](../contracts/private-project-materials.md) also
supports editor messages, small attachments and personal drafts on eligible
organization projects. Keep the opaque reference returned when you save.
Searching or summarizing uses the text of one authorized message. Each
execution checks current access, even if you submitted the request earlier.
Only the author may reopen a draft, run a summary request or read its result.

Another authorized editor can read a posted message and its attachment.
If you prepared a summary before access was withdrawn, the saved request
cannot run until access and protection are available again. Keep your
reference and ask the administrator to check both conditions. The summary
uses sentences from the message; oodhive sends no text to an external model.

## Lecture (optionnellement authentifiée)

- `GET /manifesto/api/projects` applies current permissions and successful
  content recovery before counts and pagination. Authorized search opens at
  most 256 candidates in memory. A provider refusal makes a scoped search
  unavailable; a broader search omits unavailable projects.
- `GET .../projects/{id}` checks access to the actual project. Anonymous
  reads require public visibility and a live `draft` or `active` state.
  For managed organizations, current group rules can support access and a
  confirmed withdrawal also blocks direct grants.
- Tuple `viewer@user:*` : écrit par **sentinel-sync** à la création si `visibility=public`, et sur un flip réel via `ProjectVisibilityChanged`. Manifesto n’écrit pas FGA. `publish` (lifecycle `active`) ne touche plus le wildcard. `ProjectArchived` le retire.

## Écriture

- `POST /api/projects` — authentifié ; bootstrappe **seulement le créateur** en owner (`MemberSource::Direct`).
- `POST /api/projects/{id}/join` uses a bound browser session. Joining an
  active public project grants direct `read` access; an existing member gets
  `409`. Adding someone through `POST /members` requires `Admin`.
- For organization ownership supply `owner_type=organization` and `owner_id`.
  The caller needs organization write permission. Hive also enforces current
  access and key availability.
- `PUT` requires `Write` for metadata. Where supported, a public visibility
  change requires `Admin` and emits `ProjectVisibilityChanged`. `DELETE`
  requires `Owner`; `publish` and `archive` require `Admin`.
- Composants : add / patch status / remove — `Admin` projet. L’ACL instance composant doit rester synchrone : échec de sync ACL → échec de la requête.
- Membres et grants : `Admin` + `*_param`. Self-join public via `POST .../join`. L-PARTNERSHIP ouvert.

## Limites à travailler plus tard

IDs stables — ne pas les redébattre ici, les implémenter plus tard :

| ID | Limitation |
|---|---|
| L-USER-NO-ORG | **Fait** : join public sans org. |
| L-PUBLIC-PARTICIPATE | **Fait** : join = membership `read`. |
| L-PARTNERSHIP | Pas de graphe org↔org ; un feeder parmi d’autres, pas le seul. |
| L-JOIN-PRIMITIVE | **Fait** : `POST .../join`. |
| L-LIST-GET / L-INTERNAL-FLAG | **Fait** : liste org alignée ; Internal userset live. |
| L-PUBLISH-NE-PUBLIC / L-VISIBILITY-FGA | Corrigés : publish n’écrit plus `user:*` ; PUT visibilité sync FGA via `ProjectVisibilityChanged`. |

Détail : wiki `projects/manifesto/concepts/org-owned-visibility-and-participation-limits` (section Later work).

## Catalogue composants

Appel HTTP sortant (`service.component_service`) : fail-closed, `api_key` + timeout honorés. En test : wiremock (taskboard + wiki par défaut).

`ComponentResponse.endpoint` et `access_token` restent `None` (provisioning non implémenté).

## Événements

Publiés vers `sentinel-sync-events`. Manifesto peut **consommer** `component_status_changed` si la queue est enabled. Voir [notifications.md](notifications.md) n’applique pas ici — c’est de l’AuthZ projet, pas du mail.

## Références

- [`services/Manifesto/README.md`](../../services/Manifesto/README.md), [`services/Manifesto/IMPLEMENTATION_STATUS.md`](../../services/Manifesto/IMPLEMENTATION_STATUS.md), [`services/Manifesto/http/src/lib.rs`](../../services/Manifesto/http/src/lib.rs)
- Wiki : `obsidian/AI FOR ALL/projects/manifesto/concepts/org-owned-visibility-and-participation-limits.md`
- Guides : [`services/Manifesto/docs/`](../../services/Manifesto/docs/)
