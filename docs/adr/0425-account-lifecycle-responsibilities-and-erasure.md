# ADR 0425 — Account lifecycle, community responsibilities, organization archival, and definitive content erasure

- **Status:** Proposed
- **Reality:** Implemented
- **Date:** 2026-12-29
- **Stories:** STORY-015, STORY-016, STORY-017, STORY-018, STORY-019
- **Contract:** [`docs/contracts/account-lifecycle.md`](../contracts/account-lifecycle.md)

## Context

oodhive accounts participate in organizations (owned by `Hive`), projects and
project materials/contributions (owned by `Manifesto`), and notifications (owned
by `Telegraph`), with access projected into OpenFGA by `sentinel-sync` and
admitted at the edge by `ext-authz`.

Before this decision, `IAMRusty` had no account suspension, pending deletion, or
definitive erasure lifecycle; `Hive` had no organization archival or succession
transfer flow; `Manifesto` did not distinguish independently archived projects
from projects disabled by organization archival and had no erasure/attribution
rules for messages, drafts, proposals, or incorporated contributions.

## Decision

1. **Authoritative IAM account lifecycle states.** `IAMRusty` owns four
   account states on `users.lifecycle_status`: `active`, `suspended`,
   `pending_deletion`, and `erased`. Transitioning to `suspended` or
   `pending_deletion` requires fresh `< 300 s` step-up verification
   (`HighBlastRadiusAction::SuspendOrDeleteAccount`), increments `auth_epoch`,
   marks active `iam_browser_states` rows `terminated = true` (preserving
   tombstones so `ext-authz` returns `403` rather than `503 NotVisible`),
   deletes refresh tokens, and fails closed unless both `Hive` and `Manifesto`
   synchronously confirm that no indispensable responsibility remains uncovered
   (effective transfer or completed archival). All sign-in, MFA, renew, and
   password-reset entry points enforce `lifecycle_status == 'active'`. Pending
   deletion defaults to a configurable 30-day grace period before definitive
   erasure.
2. **Scoped hidden-account follow-up without ordinary sessions.** While an
   account is in `pending_deletion`, ordinary sign-in returns a uniform
   non-disclosing refusal and no ordinary session cookie is ever issued. The
   initiator may authenticate via a dedicated follow-up boundary (password +
   TOTP when enabled, or single-use verified-email code + TOTP for passwordless
   accounts) to obtain a short-lived, single-purpose follow-up token scoped
   strictly to inspecting status, cancelling pending deletion, or cancelling a
   pending transfer invitation without unarchiving resources. Envoy strips
   `X-Account-Followup-Token` on all non-follow-up routes and strips
   `Cookie`/`Authorization`/`DPoP` on all `/iam/api/browser/account-lifecycle/*`
   routes.
3. **Owning-service responsibility & 14-day PII-free succession transfers.**
   `Hive` owns organization responsibility assessment, organization archival and
   unarchival, and 14-day organization succession transfers. `Manifesto` owns
   project responsibility assessment, project archive attribution
   (`independent` vs `organization_archive`), explicit single (`unarchive()`,
   distinct from `resume()`) and eligible-bulk project unarchival, and 14-day
   project succession transfers. Per ADR 0314 §5, `Manifesto` enforces
   platform-issuer principals on project succession transfers and filters
   organization-admin suggestions to platform-issuer principals. Each owning
   service serializes transfer acceptance vs cancellation under a database row
   lock (`SELECT ... FOR UPDATE`), records authorization-relevant transitions
   through `authorization_journal::writer::record(...)` in the same DB
   transaction (`Audience::All` for Hive ownership transfers), and retains zero
   erased-account PII on surviving pending transfers after definitive erasure.
   Nominations trigger both email and idempotent (`transfer_id`-keyed) in-app
   notifications through `Telegraph`.
4. **Cross-service outbound ports follow ADR 0104.** `IAMRusty` exposes
   `IamOutboundOverrides` and `Hive` extends `HiveOutboundOverrides` for
   synchronous pre-flight checks, cascade archival, transfer cancellation, and
   `Hive`/`Manifesto` erasure coordination; `Manifesto` reuses its existing
   `ManifestoOutboundOverrides.directory` (`OrganizationDirectory`) to observe
   organization archival status. `oodhive-monolith` injects fail-closed
   `InProcess` bridges holding `OnceLock<Weak<...>>` (preventing `Arc` cycles
   on shutdown), verifies all bridges are bound before starting background
   tasks, and fails closed (`503`) if unbound. `Telegraph` remains purely
   event-driven (consuming `UserErased` asynchronously and emitting
   notification-deletion events so `sentinel-sync` removes OpenFGA recipient
   tuples).
5. **Definitive content erasure in Manifesto (STORY-016).** Pending deletion
   and suspension never erase messages or contributions. Only definitive erasure
   erases the user's messages and attachments (leaving replies intact behind a
   `Deleted message` placeholder with zero attribution), deletes solo
   unincorporated drafts/proposals (preserving co-authored work and others'
   replies), purges author-owned private-content custody records across
   `hive_protected_records`, `hive_protected_copies`, `hive_project_preparations`,
   and `manifesto_custody_deliveries`, and retains incorporated shared work with
   identifying links stripped (`Deleted account`) without modifying shared
   content or claiming anonymization.
6. **Per-service ongoing governance (STORY-019).** Every workspace service
   records either active lifecycle handling (`IAMRusty`, `Hive`, `Manifesto`,
   `Telegraph`, `sentinel-sync`, `ext-authz`) or an explicit no-impact decision
   (`Lazaret`, `OAuthConnect`, `WorkConnect`, `apparatus-operator`). `STORY-019`
   remains open as an ongoing epic.

## Consequences

- Account deletion cannot orphan active organizations or projects, and cannot
  bypass an unreachable `Hive` or `Manifesto` check.
- All new tenant tables in `Hive` and `Manifesto` enforce purely scalar
  PostgreSQL `FORCE ROW LEVEL SECURITY` using existing `tenant-vault` GUC keys.
- Independent and organization-cascade project archives remain strictly
  distinguished during organization unarchival.
- Account reactivation never automatically unarchives organizations or projects.

## Alternatives considered

- **Async-only responsibility checks before hiding an account:** rejected
  because `STORY-015 E3` and `STORY-017 E6` explicitly forbid hiding or
  suspending an account on queued or unanswered checks.
- **Reusing ordinary browser session cookies with a restricted flag for
  `pending_deletion` follow-up:** rejected because `STORY-015 E5` forbids
  opening an ordinary session for a hidden account and separate single-purpose
  tokens prevent accidental admission on ordinary routes.
- **Treating `STORY-016` only on encrypted `private-content`:** rejected by
  owner decision in favor of a full Manifesto contribution/message/draft/
  proposal domain plus private-content linkage so threads, replies, co-authors,
  and incorporated work are all modeled truthfully.
