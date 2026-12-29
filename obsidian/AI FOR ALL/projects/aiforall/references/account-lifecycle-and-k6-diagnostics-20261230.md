---
title: >-
  Account Lifecycle Delivery (STORY-015..019), Rustls mTLS & k6 Continue-on-Failure Diagnostics (PR #201)
category: references
tags: [iam, security, testing, k6, rust]
sources:
  - docs/adr/0425-account-lifecycle-responsibilities-and-erasure.md
  - docs/contracts/account-lifecycle.md
  - ops/deploy/security/postgres-rls-roles.sql
  - ops/tests/k6/lib/summary.js
  - ops/tests/k6/ci/campaign.py
  - ops/tests/k6/ci/reporting.py
  - ops/tests/k6/tests/test_scenario_k6_contract.py
  - .agents/skills/aiforall-k6/SKILL.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/201
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/52627919680
summary: >-
  Distills PR #201 (STORY-015..019, ADR 0425): cross-service account lifecycle and GDPR erasure, rustls mTLS and dual-bind test pitfalls, and k6 continue-on-failure diagnostics with deterministic guards.
provenance:
  extracted: 0.88
  inferred: 0.12
  ambiguous: 0.00
created: 2026-12-30
updated: 2026-12-30
---

# Account Lifecycle Delivery (STORY-015..019), Rustls mTLS & k6 Continue-on-Failure Diagnostics (PR #201)

[PR #201](https://github.com/Djoe-Denne/IAMRusty/pull/201) (`feat/account-lifecycle-stories-015-019`, verified on `e1178085`, [CI run 52627919680](https://github.com/Djoe-Denne/IAMRusty/actions/runs/52627919680)) delivered `STORY-015`, `STORY-016`, `STORY-017`, `STORY-018`, and the current workspace scope of `STORY-019` under ADR 0425 (`docs/adr/0425-account-lifecycle-responsibilities-and-erasure.md`) and `docs/contracts/account-lifecycle.md`. Beyond the product scope, qualifying the wave on hosted Kind exposed four reusable platform lessons across Rust TLS, integration-test readiness, k6 E2E failure reporting, and PR sizing. ^[extracted]

## 1. Account Lifecycle & Responsibility Architecture (ADR 0425)

- **Authoritative IAM states & fail-closed boundaries:** `IAMRusty` owns `users.lifecycle_status` (`active`, `suspended`, `pending_deletion`, `erased`). Transitioning to `suspended` or `pending_deletion` requires fresh `< 300 s` step-up (`HighBlastRadiusAction::SuspendOrDeleteAccount`), bumps `auth_epoch`, marks `iam_browser_states.terminated = true` (preserving tombstones so `ext-authz` returns `403` rather than `503 NotVisible`), deletes refresh tokens, and fails closed (`503`/`409`) unless both `Hive` and `Manifesto` synchronously confirm zero blocking responsibilities. ^[extracted]
- **Sessionless `pending_deletion` follow-up boundary:** Ordinary sign-in, MFA, renew, and password-reset endpoints require `lifecycle_status == 'active'`. Hidden-account follow-up uses `/iam/api/browser/account-lifecycle/*` with a single-purpose `X-Account-Followup-Token` header and zero ordinary session cookies; Envoy strips `Cookie`/`Authorization`/`DPoP` on follow-up routes and strips `X-Account-Followup-Token` everywhere else. Closing the follow-up UI revokes the token server-side immediately via `POST .../follow-up/close` (`204`, `S-11.4`). ^[extracted]
- **Owning-service responsibilities, 14-day PII-free transfers & archival attribution:**
  - `Hive` owns organization responsibilities, organization archival/unarchival (cascading synchronously to Manifesto with `archive_reason = organization_archive`), and 14-day PII-free succession transfers.
  - `Manifesto` owns project responsibilities, `archive_reason` (`independent` vs `organization_archive`), `ProjectStatus::Draft -> Archived`, a dedicated `unarchive()` transition distinct from `resume()`, eligible-bulk unarchival (which never reopens `independent` archives), and platform-issuer project succession transfers.
  - Accept vs cancel races on transfers are serialized under `SELECT ... FOR UPDATE`; accepted transfers record `authorization_journal::writer::record(...)` (`Audience::All` for Hive ownership transfers) inside the same DB transaction so `sentinel-sync` projects OpenFGA tuples atomically. ^[extracted]
- **Definitive content erasure (`STORY-016`):** Only definitive erasure (never `suspended` or `pending_deletion`) erases messages and attachments (`Deleted message`, zero attribution, replies intact), hard-deletes solo unincorporated drafts/proposals (retaining co-authored work and others' replies with erased identity stripped), purges author-owned private-content custody records across `hive_protected_records`, `hive_protected_copies`, `hive_project_preparations`, and `manifesto_custody_deliveries`, and keeps incorporated shared work verbatim with identifying links stripped (`Deleted account`, `anonymized: false`). ^[extracted]
- **RLS hardening & GDPR outbox retention (`S-11.2`, `S-11.5`):** All five new tenant tables enforce purely scalar `FORCE ROW LEVEL SECURITY` (denormalizing `author_user_id`/`author_issuer` on `project_contribution_attachments` to avoid `EXISTS` subqueries) and are mirrored in `ops/deploy/security/postgres-rls-roles.sql`. A dedicated non-login role `manifesto_rls_lookup` (`BYPASSRLS`, column-level `SELECT` only on non-content scoping columns of `public.projects`) owns narrow `SECURITY DEFINER` ID-only helpers so `manifesto_app` and `manifesto_migrator` remain strictly `NOBYPASSRLS`. On erasure and every 24h sweep, IAM/Hive/Manifesto purge published lifecycle/transfer-invitation outbox rows so `nominee_email` and challenge metadata do not linger. Independent `security-reviewer` issued `APPROVE`. ^[extracted]
- **Per-service `STORY-019` governance:** `IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, `sentinel-sync`, and `ext-authz` implement active lifecycle handling; `Lazaret`, `OAuthConnect`, `WorkConnect`, and `apparatus-operator` have recorded explicit no-impact decisions. Web UI was delivered and visually verified across all three MUI themes (`Carnet commun`, `Forge ouverte`, `Agora`). ^[extracted]

## 2. Rustls mTLS & Dual-Bind Readiness Lessons

- **Workspace `openidconnect` pulls `native-tls` — always pin `.use_rustls_tls()` on custom PEM mTLS clients:** Because workspace dependencies enable `reqwest`'s `native-tls` feature transitively, calling `reqwest::Client::builder()` without `.use_rustls_tls()` selects native-tls instead of rustls, breaking custom PKCS#8 PEM client identities and CA bundles (`Certificate::from_pem_bundle`) inside Linux Kind pods even when local compilation succeeds. Every S2S mTLS HTTP adapter (`services/IAMRusty/infra/src/repository/account_lifecycle_peers.rs`, `services/Hive/infra/src/repository/account_lifecycle.rs`) must explicitly call `.use_rustls_tls().no_proxy().tls_built_in_root_certs(false)` and back it with `rcgen`-generated mTLS unit tests. ^[extracted]
- **Dual-bind TLS listener startup race under `llvm-cov`:** `services/Hive/tests/https_mesh_optional_mtls.rs` (and directory tests) flaked under instrumented coverage because test setup waited only for the HTTP port while the companion HTTPS mTLS listener was still binding. Dual-bind test harnesses must await readiness on both HTTP and HTTPS listeners (`wait_dual_bind_ready`) before issuing client requests. ^[extracted]
- **Why local `preflight.py` cannot catch Kind-only wiring bugs:** `ops/ci/preflight.py` intentionally stays offline (no Docker/Kind) so developers get fast local feedback. Cross-pod mTLS config wiring (`[account_lifecycle.hive]`/`[account_lifecycle.manifesto]` in generated IAM `k6.toml`), shared fixture state left by earlier helpers (`auth-browser-logout` leaving a personal project blocking `owner`), and exact catalog request counts (`81` vs `76`) can only surface in live Kind E2E — which made fail-fast E2E reporting especially costly. ^[inferred]

## 3. k6 Continue-on-Failure, Itemized Diagnostics & Anti-Fail-Fast Guard

During PR #201 qualification, four separate bugs inside the new `account-lifecycle` shard required four consecutive CI pushes because the scenario aborted on its first failing assertion and `campaign.py` stopped a shard on its first failing case. Commit `e1178085` eliminated that blind loop end-to-end: ^[extracted]

1. **Sanitized per-check failure sidecar (`ops/tests/k6/lib/summary.js`):** `createFailureTracker` records non-fatal check failures into `summary.json.failures.json` as a strictly bounded map `{declared_check_name: http_status_int}` (never response bodies, tokens, emails, cookies, or headers).
2. **Non-fatal scenario checks (`account-lifecycle.js`, `instant-revocation.js`):** Assertion checks continue executing to the end of the scenario; `required = true` is reserved strictly for hard prerequisites whose absence prevents building downstream requests (e.g., an authenticated session or created entity ID).
3. **Per-shard continue-on-failure & itemized reporting (`campaign.py`, `reporting.py`):** `run_cases()` continues independent cases within a shard after a case failure, marking only unmet prerequisite dependents as `skipped_due_to_prerequisite`, preserving the original typed failure (`EvidenceError`/`Refused`/`Rejected`), and printing itemized stdout summaries (`print_shard_failures`). `reporting.py` validates `failures.json` (`validated_failure_statuses`) and annotates each failed check with `(HTTP <code>)` plus exact request cardinality mismatches (`requests=<got> (expected <N>)`).
4. **Deterministic contract guard (`ops/tests/k6/tests/test_scenario_k6_contract.py`):** `test_scenarios_keep_non_fatal_checks_and_no_fail_fast_observe` mechanically forbids `record(..., true)` inside `observe()`, locks shrinking per-scenario ratchet ceilings on existing scenarios, and caps every new scenario at `<= 3` fatal prerequisites, complemented by `.agents/skills/aiforall-k6/SKILL.md` for judgment calls. ^[extracted]

## 4. Delivery Wave Sizing Lesson

Bundling five cross-service hexagonal stories (`STORY-015`..`STORY-019`) with the 90% SonarCloud new-code coverage gate into one PR yielded `+31,758 / -1,114` lines across 223 files (~53.5% production Rust/Web/SQL, ~40.0% tests/twins/k6, ~5.3% ADRs/contracts, ~1.2% Envoy/RLS/ops). While technically coherent under one contract, a 30k-line diff exceeds comfortable human review capacity. For future multi-story waves spanning 3+ services, split delivery into 2–3 coherent 6–10k-line PRs (for example: core domain/API contracts -> erasure & RLS -> Web UI & k6 shard) rather than a single monolithic wave PR. ^[inferred]

## 5. Verification Evidence & Boundaries

- **Hosted CI & E2E on `e1178085` ([run 52627919680](https://github.com/Djoe-Denne/IAMRusty/actions/runs/52627919680)):** `71 pass / 0 fail / 0 pending` — all 7 k6 Kind shards (including `account-lifecycle`: 16/16 checks, 81 exact requests), `Merge Kind shards`, all 5 Playwright shards, all Rust coverage/IT shards, CodeQL, Verus/Kani, and SonarCloud Quality Gate `OK` (`90.0%` new coverage, `0` code smells).
- **k6 framework unit verification (`e1178085`):** 511/511 Python k6 tests (`ops/tests/k6/tests/`) and 28/28 Node k6 tests passed; Web Vitest `AccountLifecycle.test.tsx` (17/17) passed with 0 ESLint warnings and 0 `tsc` errors.
- **Closeout:** `STORY-015`..`STORY-019` marked `Done` via Backlog CLI; final docs/backlog commit merged into `master` with explicit owner admin-bypass authorization immediately after the 71/71 green code revision. ^[extracted]

## Related Pages

- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]]
- [[projects/aiforall/references/security-hardening-core-and-kind-20261224|Core & Kind Security Hardening Wave (2026-12-24)]]
- [[projects/aiforall/product-stories|Product stories]]
- [[projects/aiforall/concepts/https-platform-mesh|HTTPS platform mesh]]
- [[projects/aiforall/aiforall|oodhive]]
