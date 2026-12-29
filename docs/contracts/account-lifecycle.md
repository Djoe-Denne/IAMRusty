# Account lifecycle, responsibilities, archival, and content erasure contract

**Status:** Proposed — companion to [ADR 0425](../adr/0425-account-lifecycle-responsibilities-and-erasure.md).
Covers `STORY-015`, `STORY-016`, `STORY-017`, `STORY-018`, and the current
workspace scope of ongoing epic `STORY-019`.

## 1. Security boundary triage (Turn 0)

- **Security boundary impact:** `touched` (`IAMRusty`, `Hive`, `Manifesto`,
  `Telegraph`, `sentinel-sync`, `ext-authz`, `browser-session-proof`, `web`).
- **Exposed surfaces:**
  - `IAMRusty`: `/iam/api/me/lifecycle/*`, `/iam/api/browser/account-lifecycle/*`,
    internal lifecycle endpoints guarded by mTLS peer SAN.
  - `Hive`: organization `/archive`, `/unarchive`, `/succession-transfers*`,
    `/api/me/responsibilities`, `/api/me/succession-transfers`,
    `/api/succession-transfers/{transfer_id}/{accept,decline}`, and internal
    peer-SAN lifecycle endpoints.
  - `Manifesto`: project `/unarchive`, organization bulk `/projects/unarchive`,
    `/archived-projects`, `/succession-transfers*`, `/api/me/responsibilities`,
    `/api/me/succession-transfers`, `/api/succession-transfers/{transfer_id}/{accept,decline}`,
    `/api/projects/{project_id}/contributions*`, and internal peer-SAN
    lifecycle endpoints.
- **Abuse cases (proven with negative tests before implementation):**
  1. *Cross-tenant hijacking / unauthorized unarchival:* An authenticated user
     in Organization B attempts to read Organization A's responsibilities,
     archive/unarchive Organization A, accept/decline/cancel another user's
     succession transfer, or reopen an independently archived project via
     organization `all_eligible` unarchival -> refused (`403`/`404`), zero
     cross-tenant data disclosed.
  2. *Session bypass on suspended / hidden / erased accounts:* A user with a
     prior browser session or a `pending_deletion` follow-up token attempts to
     call ordinary protected endpoints, renew an old session, create/move a
     project, or initiate suspension/deletion without `< 300 s` fresh step-up ->
     refused fail-closed (`401`/`403`), zero ordinary session cookie minted.
  3. *Unverified bypass & PII leakage:* A user attempts to suspend or hide an
     account while `Hive` or `Manifesto` is unavailable or while a transfer is
     only `pending` -> refused (`503`/`409`), account stays in preparation.
     After definitive erasure, surviving transfer records contain zero erased
     initiator PII, solo messages/attachments/drafts return `Deleted message`
     without body/attachment/attribution, and incorporated work renders
     `Deleted account` without altering shared body content.
  4. *Accept-vs-cancel race:* Concurrent nominee `accept` and initiator `cancel`
     on the same transfer are serialized via `SELECT ... FOR UPDATE`; exactly
     one succeeds and the other receives `409 Conflict`.
- **Controls by construction:**
  - `RouteBuilder` `.authenticated()` + `.with_permission_on*` on all tenant
    mutations (`ARCH013` / `ARCH014`).
  - `HighBlastRadiusAction::SuspendOrDeleteAccount`,
    `DeleteOrArchiveOrganization`, `ElevateOrganizationRole`, and
    `TransferProjectOwnership` (`< 300 s` step-up).
  - Purely scalar `FORCE ROW LEVEL SECURITY` using existing allowlisted
    `tenant-vault` GUC keys (`ARCH015` / `HARDENED-008`).
  - `ADR 0104` `*OutboundOverrides` with fail-closed `oodhive-monolith`
    `InProcess` bridges and mTLS peer-SAN HTTP adapters in standalone mode.
- **Backend k6 E2E decision:** `required` (covers `STORY-015 E1–E6`,
  `STORY-016 E1–E5`, `STORY-017 E1–E7`, `STORY-018 E1–E4`, and `STORY-019`
  across deployed gateway, IAM, Hive, Manifesto, Telegraph, and OpenFGA).

## 2. IAMRusty lifecycle contract

### States and persistence

`users.lifecycle_status` holds one of:
- `active` (default)
- `suspended` (`suspended_at` set)
- `pending_deletion` (`deletion_requested_at` and `erasure_due_at` set; default
  grace window = 30 days, configurable via `account_lifecycle.deletion_grace_days`,
  bounds `1..=365`)
- `erased` (`erased_at` set; all PII cleared: `username`, `avatar_url`,
  `password_hash` set to `NULL`; rows deleted/scrubbed from `user_emails`,
  `identities`, `provider_tokens`, `totp_credentials`, `iam_totp_recovery`,
  `iam_totp_notices`, `iam_authenticator_changes`, `user_email_verification`,
  `password_reset_tokens`, `password_reset_email_cooldowns`,
  `password_reset_delivery_events`, `profile_email_verifications`,
  `oauth_transactions`, `iam_browser_link_attempts`, `iam_browser_work_attempts`,
  `iam_lifecycle_challenges`, `iam_browser_registrations`,
  `iam_browser_signup_transactions`, `refresh_tokens`, `iam_browser_states`,
  and `iam_deletion_followup_tokens`)

### HTTP endpoints

| Method & path | Auth & guards | Behavior |
|---|---|---|
| `GET /iam/api/me/lifecycle` | Browser session | Returns `{ status, suspended_at, deletion_requested_at, erasure_due_at, deletion_grace_days }`. |
| `GET /iam/api/me/lifecycle/responsibilities` | Browser session | Queries `Hive` and `Manifesto` concurrently with bounded <= 3 s timeout; returns per-service `{ hive, manifesto, all_clear }` where each service is `ready` or `unavailable`. Web UI also queries `GET /hive/api/me/responsibilities` and `GET /manifesto/api/me/responsibilities` directly in parallel so each service displays progressively as results arrive (`STORY-015 E1`). Never treats a missing response as clear. |
| `POST /iam/api/me/lifecycle/suspend` | Browser session + fresh `< 300 s` step-up (`suspend_or_delete_account`) | Verifies both `Hive` and `Manifesto` synchronously (`503` if either unavailable, `409` if any blocking responsibility remains). Atomically marks `suspended`, bumps `auth_epoch`, sets `iam_browser_states.terminated = true` (preserving tombstones so `ext-authz` returns `403` rather than `503`), deletes refresh tokens, records `UserSuspended` outbox event. |
| `POST /iam/api/me/lifecycle/deletion` | Browser session + fresh `< 300 s` step-up (`suspend_or_delete_account`) | Requires `{ "acknowledge_irreversible_effects": true }`. Verifies both `Hive` and `Manifesto` synchronously (`503`/`409`). Atomically marks `pending_deletion`, sets `erasure_due_at`, bumps `auth_epoch`, sets `iam_browser_states.terminated = true`, deletes refresh tokens, records `UserDeletionPending` outbox event. Does not erase messages or contributions. |
| `POST /iam/api/browser/account-lifecycle/challenge-code` | Dedicated browser boundary (`no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Rate-limited single-use 6-digit verification code sent to verified account email for passwordless (`GitHub`/SSO) reactivation or `pending_deletion` follow-up; uniform `202` response regardless of account existence/status. |
| `POST /iam/api/browser/account-lifecycle/reactivate` | Dedicated browser boundary (origin/CSRF, rate limit, `no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Accepts `{ email, password?, verification_code?, totp_code? }`. Verifies password or verified-email code plus TOTP (if enabled) for a `suspended` account; transitions `suspended -> active`, emits `UserReactivated`. Never unarchives organizations or projects. |
| `POST /iam/api/browser/account-lifecycle/follow-up/authenticate` | Dedicated browser boundary (`no-store`, zero `Set-Cookie`, rejects `Cookie`/`Authorization`/`DPoP`) | Accepts `{ email, password?, verification_code?, totp_code? }` for a `pending_deletion` account. Returns `{ followup_token, expires_at, status: "pending_deletion", deletion_requested_at, erasure_due_at, pending_transfers }` without ever creating an ordinary session. |
| `GET /iam/api/browser/account-lifecycle/follow-up/status` | `X-Account-Followup-Token` header only (`no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Returns current `pending_deletion` metadata and live pending transfers from `Hive` and `Manifesto` (bounded <= 3 s timeout within `browser_session::boundary`'s 5 s budget). |
| `POST /iam/api/browser/account-lifecycle/follow-up/cancel-deletion` | `X-Account-Followup-Token` header only (`no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Transitions `pending_deletion -> active`, revokes follow-up tokens, emits `UserDeletionCancelled`. Does not undo completed transfers or archives or auto-cancel pending transfer invitations. |
| `POST /iam/api/browser/account-lifecycle/follow-up/cancel-transfer` | `X-Account-Followup-Token` header only (`no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Accepts `{ scope: "organization" | "project", resource_id, transfer_id }`. Delegates to owning service to cancel a still-pending transfer without unarchiving the resource (`409` if already effective). |
| `POST /iam/api/browser/account-lifecycle/follow-up/close` | `X-Account-Followup-Token` header only (`no-store`, rejects `Cookie`/`Authorization`/`DPoP`) | Immediately revokes the active follow-up token server-side (`204 No Content`, idempotent) when the user closes the limited follow-up panel (`S-11.4`). |

All ordinary authentication and recovery entry points (`/iam/api/browser/password`,
GitHub OAuth, Enterprise SSO, `/iam/api/browser/mfa`, `/iam/api/browser/renew`,
and `/iam/api/auth/password/reset-{request,validate,confirm}`) enforce
`users.lifecycle_status == 'active'` fail-closed, returning uniform
non-disclosing refusals for `pending_deletion` and `erased` accounts and zero
session cookies. Envoy disables `ext_authz` only on the 7
`/iam/api/browser/account-lifecycle/*` paths with `request_headers_to_remove:
[authorization, cookie, dpop]` and strips `x-account-followup-token` on all
other routes.

### Definitive erasure execution

IAM's background erasure task (started only after monolith bridges are bound,
plus an internal peer-SAN guarded
`POST /iam/internal/account-lifecycle/v1/erasure/run-due` for deterministic
operator/test execution) selects `pending_deletion` accounts whose
`erasure_due_at <= now`, invokes `Hive` and `Manifesto` erasure hooks
idempotently (via ADR 0104 `IamOutboundOverrides`), emits `UserErased` in
outbox (consumed asynchronously by `Telegraph`), and commits IAM PII erasure
(including hard-deleting `iam_browser_states`).

## 3. Hive contract (Organizations, responsibilities, transfers, archival)

- `organizations` gains `archived_at`, `archived_by_user_id`, `archived_by_issuer`.
- `organization_succession_transfers` (RLS-guarded, 14-day default expiry)
  stores `token_digest` (SHA-256), `nominee_user_id`, `nominee_issuer`,
  `nominee_email`, nullable `initiator_user_id` / `initiator_issuer` (scrubbed
  to `NULL` on definitive erasure), `status` (`pending | accepted | declined | cancelled | expired`),
  `expires_at`, `resolved_at`.
- **Responsibility rule:** Active organizations where caller holds effective
  indispensable authority (`owner`, or sole active `admin` with no other active
  `owner`/`admin`) are blocking unless archived or effectively covered by
  another active authorized member. A `pending` transfer alone never clears a
  blocker. Every blocking actor (`Owner` or sole `Admin`) has at least one
  authorized resolution action: `Owner` may nominate an `owner` successor or
  archive the organization; a sole active `Admin` may nominate an `admin`
  successor or archive the organization (`Permission::Admin`).
- **RLS & Authorization Journal:** `organization_succession_transfers` uses
  purely scalar `FORCE ROW LEVEL SECURITY` (`organization_id = current_org_id`
  OR `(nominee_user_id = current_user_id AND nominee_issuer = current_issuer)`
  OR `(initiator_user_id = current_user_id AND initiator_issuer = current_issuer)`
  OR `token_digest = current_invitation_token_digest`). Transfer acceptance
  records an `authorization_journal::writer::record(...)` entry with
  `Audience::All` in the same DB transaction so `sentinel-sync` live mode
  updates OpenFGA tuples atomically.
- **Post-erasure ownership & custody purge:** On `on_account_erased(principal)`,
  Hive scrubs `initiator_user_id` and `initiator_issuer` to `NULL` on surviving
  transfers, removes the erased principal's membership and OpenFGA grants
  (keeping `organizations.owner_user_id` as an opaque tombstone UUID paired
  with `owner_erased = true` when archived pending a surviving transfer, then
  replacing it cleanly when the nominee accepts), and exposes an internal
  custody erasure method purging erased-user personal/message records across
  `hive_protected_records`, `hive_protected_copies`, and
  `hive_project_preparations`.
- **Routes:**
  - `GET /hive/api/me/responsibilities`
  - `POST /hive/api/organizations/{organization_id}/archive` (`.authenticated()`
    + `.with_permission_on(Permission::Admin, "organization")` + step-up
    `delete_or_archive_organization`; synchronously cascades to Manifesto
    `archive_reason = organization_archive`)
  - `POST /hive/api/organizations/{organization_id}/unarchive` (`.authenticated()`
    + `.with_permission_on(Permission::Admin, "organization")` + step-up
    `delete_or_archive_organization`; never auto-reopens projects)
  - `POST /hive/api/organizations/{organization_id}/succession-transfers`
    (`.authenticated()` + `.with_permission_on(Permission::Admin, "organization")`
    + step-up `elevate_organization_role`; `target_role = "owner"` additionally
    requires `Owner`; emits `OrganizationSuccessionTransferInvited`)
  - `POST /hive/api/organizations/{organization_id}/succession-transfers/{transfer_id}/cancel`
    (`.authenticated()` + `.with_permission_on_param(Permission::Admin, "organization", "organization_id")`,
    `SELECT ... FOR UPDATE`, never unarchives)
  - `GET /hive/api/me/succession-transfers`
  - `POST /hive/api/succession-transfers/{transfer_id}/accept` (nominee only,
    `SELECT ... FOR UPDATE`, works post-erasure, records `authorization_journal`
    + emits `OrganizationSuccessionTransferAccepted`, never auto-unarchives)
  - `POST /hive/api/succession-transfers/{transfer_id}/decline` (nominee only,
    `SELECT ... FOR UPDATE`)

## 4. Manifesto contract (Project archival, transfers, STORY-016 content)

- `projects` gains `archive_reason` (`independent | organization_archive`),
  `archived_at`, `archived_by_user_id`, `archived_by_issuer`,
  `created_by_erased`, `owner_erased`. Existing `status = 'archived'` rows are
  backfilled to `archive_reason = 'independent'`. `ProjectStatus` adds a
  dedicated `unarchive()` transition (`Archived -> Active`) distinct from
  `resume()` so `/resume` cannot bypass `archive_reason` or parent-org checks.
- `project_succession_transfers` mirrors Hive's 14-day PII-free succession
  transfer model (purely scalar RLS by `project_id`, `nominee_user_id`+`nominee_issuer`,
  `initiator_user_id`+`initiator_issuer`, or `token_digest`). Per ADR 0314 §5,
  Manifesto enforces platform-issuer principals on project succession transfers
  and filters organization-admin suggestions to platform-issuer principals.
- **Responsibility, transfer & planning rules (`STORY-015`, `STORY-017`):**
  - Organizations and their projects are returned together with inherited admin
    coverage awareness (`admin from organization` in `ops/openfga/model.fga`
    covers project `admin`, whereas project `owner` requires explicit ownership
    coverage): each project item reports `required_responsibility`,
    `covered_by_org_inheritance`, and `requires_direct_project_transfer`.
  - For uncovered org projects, eligible platform-issuer organization admins
    are suggested first (unselected when multiple; suggestions grant zero
    rights).
  - Project transfer routes:
    - `GET /manifesto/api/me/responsibilities` (`.authenticated()`)
    - `POST /manifesto/api/projects/{project_id}/succession-transfers`
      (`.authenticated()` + `.with_permission_on(Permission::Owner, "project")`
      + step-up `transfer_project_ownership`; emits `ProjectSuccessionTransferInvited`)
    - `POST /manifesto/api/projects/succession-transfers/bulk` (`.authenticated()`
      + step-up `transfer_project_ownership`; applies ONLY to eligible projects
      in caller's plan with no pending relay selected; replacing an existing
      relay requires an explicit per-project call)
    - `POST /manifesto/api/projects/{project_id}/succession-transfers/{transfer_id}/cancel`
      (`.authenticated()` + `.with_permission_on_param(Permission::Owner, "project", "project_id")`,
      `SELECT ... FOR UPDATE`, never unarchives)
    - `GET /manifesto/api/me/succession-transfers`,
      `POST /manifesto/api/succession-transfers/{transfer_id}/accept`,
      `POST /manifesto/api/succession-transfers/{transfer_id}/decline`
      (`.authenticated()`, `SELECT ... FOR UPDATE`, works post-erasure, records
      `authorization_journal` + emits `ProjectSuccessionTransferAccepted`,
      never auto-unarchives)
  - Organization archival cascade marks non-archived org projects as
    `status = archived, archive_reason = organization_archive` while preserving
    already independently archived projects (`archive_reason = independent`),
    and clears pending plan relay selections for those projects without
    revoking already-effective grants (`STORY-017 E5`).
  - `STORY-017 E7`: Suspended/pending-deletion/erased accounts cannot act to
    create a project; cross-org project move is absent in the current API (any
    future move route must enforce active-account and non-reopening invariants);
    planning never creates sticky auto-nominations for projects created later.
- **Unarchival (`STORY-018`):**
  - `GET /manifesto/api/organizations/{organization_id}/archived-projects`
    (`.authenticated()` + `.with_permission_on_param(Permission::Read, "organization", "organization_id")`)
  - `POST /manifesto/api/projects/{project_id}/unarchive` (`.authenticated()`
    + `.with_permission_on(Permission::Admin, "project")`; requires fresh
    `make_project_public` step-up when `visibility == public`; verifies parent
    org is not archived via existing `OrganizationDirectory` outbound port;
    clears `archive_reason`/`archived_at`/`archived_by_*`; records
    `authorization_journal` + emits `ProjectUnarchived`)
  - `POST /manifesto/api/organizations/{organization_id}/projects/unarchive`
    (`.authenticated()` + `.with_permission_on(Permission::Admin, "organization")`;
    `mode: "selected" | "all_eligible"`; `all_eligible` ONLY unarchives
    `archive_reason = organization_archive` projects authorized for the caller,
    never `independent` archives; enforces `make_project_public` step-up if any
    reopened project is `public`).
- **Content erasure (`STORY-016`):**
  - `project_contributions` (`message | draft | proposal | incorporated`),
    `project_contribution_attachments` (denormalizing `author_user_id` &
    `author_issuer` for purely scalar RLS — zero `EXISTS` subqueries!), and
    `manifesto_private_material_authors` (scalar RLS by `project_id` or
    `author_user_id`+`author_issuer`).
  - Routes:
    - `GET /manifesto/api/projects/{project_id}/contributions` (`.authenticated()`
      + `.with_permission_on(Permission::Read, "project")`)
    - `POST /manifesto/api/projects/{project_id}/contributions` (`.authenticated()`
      + `.with_permission_on(Permission::Write, "project")`; creates message,
      reply via `parent_id`, solo/co-authored draft or proposal, or attaches file)
    - `POST /manifesto/api/projects/{project_id}/contributions/{contribution_id}/incorporate`
      (`.authenticated()` + `.with_permission_on_param(Permission::Write, "project", "project_id")`)
  - On definitive erasure (`apply_account_erasure`, NEVER on `pending_deletion`
    or `suspended`):
    - User's messages: delete attachments, clear body and identifying author
      fields (`author_user_id = NULL`, `author_issuer = NULL`,
      `author_display_label = NULL`), set `deleted_placeholder = true` (renders
      `"Deleted message"` with zero attribution), leaving all other users'
      replies untouched.
    - User's solo unincorporated drafts/proposals (zero co-authors, no replies
      from others): hard delete. If co-authored (erased user is primary author
      or in `co_author_user_ids`) or has other users' replies: keep content,
      remove erased user from `author_user_id`/`co_author_user_ids`, and set
      `author_display_label = "Deleted account"` when primary author was erased.
    - Incorporated shared project work & `projects.created_by`: keep content
      verbatim (never auto-edit, inspect, or hide; `anonymized: false`), strip
      `author_user_id` / `author_issuer`, set `author_display_label = "Deleted account"`,
      and set `projects.created_by_erased = true` (via narrow `SECURITY DEFINER`
      creator-project ID lookup matching `m20261228_000001`).
    - Encrypted `private-content`: purge erased user's personal drafts/jobs/
      summaries and solo messages/attachments across `hive_protected_records`,
      `hive_protected_copies`, `hive_project_preparations`, and
      `manifesto_custody_deliveries`; reading an erased message returns
      `Deleted message` without text, attachment, or attribution.

## 5. Per-service STORY-019 coverage matrix

| Service / Worker | Lifecycle impact | Scope implemented / decision |
|---|---|---|
| `IAMRusty` | Impacted | Authoritative states (`active`, `suspended`, `pending_deletion`, `erased`), step-up, session revocation, limited follow-up, PII erasure, outbox events. |
| `Hive` | Impacted | Org archival/unarchival, responsibilities, 14-day PII-free succession transfers, custody erasure hook, member/owner updates. |
| `Manifesto` | Impacted | Project `archive_reason`, individual & eligible-bulk unarchival, project responsibilities & 14-day transfers, `STORY-016` contribution & private-content erasure. |
| `Telegraph` | Impacted | Consumes transfer invitation events (`CompositeEventProcessor` with idempotent `transfer_id` in-app dedup) to send email + in-app notifications; consumes `UserErased` asynchronously to delete notifications/deliveries and emit `NotificationsErased` so `sentinel-sync` removes OpenFGA recipient tuples. |
| `sentinel-sync` | Impacted | Translates journal-bound org/project succession transfer acceptance and project unarchive plus `Telegraph` notification erasure into OpenFGA tuples; explicit no-impact on IAM-only lifecycle events. |
| `ext-authz` | Impacted | Immediately denies terminated/epoch-bumped sessions (`403`) via `auth_epoch` / `iam_browser_session_admission`; blocks follow-up tokens from ordinary API routes. |
| `Lazaret` | Explicit no-impact | Stateless capability gateway with no human account PII or user-lifecycle storage. |
| `OAuthConnect` | Explicit no-impact | Stateless federated OAuth/OIDC protocol connector with no persistent user accounts. |
| `WorkConnect` | Explicit no-impact | Organization-owned external directory/SCIM sync bridge with no oodhive human account lifecycle storage. |
| `apparatus-operator` | Explicit no-impact | Kubernetes plugin reconciler operating on project bindings with no human account data. |

## 6. RLS hardening & GDPR outbox retention (`S-11.2`, `S-11.5`)

- **Canonical RLS mirror & `manifesto_rls_lookup` (`S-11.2`):** All 5 new tenant
  tables (`organization_succession_transfers`, `project_succession_transfers`,
  `project_contributions`, `project_contribution_attachments`,
  `manifesto_private_material_authors`) are mirrored in
  `ops/deploy/security/postgres-rls-roles.sql` and continuously audited by
  `ops/ci/tenant_vault_proof.py`. A dedicated non-login role
  `manifesto_rls_lookup` (`NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE BYPASSRLS`,
  column-level `SELECT` only on non-content scoping columns of `public.projects`)
  owns the narrow `SECURITY DEFINER` ID-only helpers
  `public.list_creator_project_ids(uuid)` and
  `public.list_organization_project_owners(uuid, integer)` so `FORCE ROW LEVEL
  SECURITY` never hides private org projects whose creator was erased while
  `manifesto_app` and `manifesto_migrator` remain strictly `NOBYPASSRLS`.
- **GDPR outbox retention (`S-11.5`):**
  - `IAMRusty`: `finalize_erasure` immediately deletes already-`published`
    `account_lifecycle_challenge_requested` outbox rows for the erased user;
    every due-erasure sweep cycle purges published challenge outbox rows and
    expired rows in `iam_lifecycle_challenges` / `iam_deletion_followup_tokens`
    older than 24 hours.
  - `Hive` & `Manifesto`: `apply_account_erasure` immediately deletes
    already-`published` `organization_succession_transfer_invited` /
    `project_succession_transfer_invited` outbox rows matching the erased
    nominee or older than 24 hours so `nominee_email` never lingers in
    published outbox history.
