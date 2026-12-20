---
title: >-
  k6 5-Shard Rebalance, Local-Daemon Packaging, and Mechanical CI Budget Gate (PR #158)
category: reference
tags: [testing, ci, k6, ops, guardrails]
sources:
  - ops/ci/budget_check.py
  - ops/tests/test_ci_budget.py
  - ops/tests/k6/ci/campaign.py
  - ops/tests/k6/ci/package.py
  - ops/tests/k6/ci/image_input.py
  - ops/tests/k6/ci/custody_lab.py
  - ops/tests/k6/ci/verify-shared-custody.js
  - ops/tests/k6/ci/pr_qualification.py
  - ops/tests/k6/ci/reporting.py
  - .github/workflows/ci.yml
  - .github/workflows/k6-e2e.yml
  - .githooks/pre-commit
  - docs/guides/ci-test-framework-and-artifacts.md
  - AGENTS.md
summary: >-
  PR #158 rebalances hosted Kind k6 E2E into 5 --local-daemon shards, skips unused companions/Chromium, hardens standalone custody/PR mergeable checks, and adds ops/ci/budget_check.py to block CI bloat.
provenance:
  extracted: 0.94
  inferred: 0.06
  ambiguous: 0.00
created: 2026-12-20T18:45:00Z
updated: 2026-12-20T18:45:00Z
---

# k6 5-Shard Rebalance, Local-Daemon Packaging, and Mechanical CI Budget Gate (PR #158)

Following the organization directory, custody, and crypto-qualification deliveries (PRs #154–#156), `master` push run `50643860572` pushed the `enterprise-work` k6 shard to **19m36s (`1176s`)** and `browser-account` to **16m46s (`1006s`)** (`27m57s` total wall-clock). `Djoe-Denne/IAMRusty#158` (`a71ae9b2`, `perf/ci-k6-shards-and-budget-gate`) addressed both the immediate k6 E2E bottleneck and the lack of mechanical enforcement preventing future PRs from re-bloating shards.

For the broader framework architecture and artifact custody model, see [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]] and [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|CI Acceleration P1–P6 & Hosted Benchmark (PR #157)]].

## 1. Five-Shard Kind E2E Rebalance & Conditional Stack Provisioning

`ops/tests/k6/ci/campaign.py` replaced the 3-shard partition with 5 explicit shards (`SHARDS`, `SHARD_ASSIGNMENTS`), skipping companion microservices (`shard_needs_companions`) and disposable Chromium containers (`shard_needs_browser`) on shards that do not exercise them:

- `transport-oauth` (`400s` / `70` checks, Chromium, no companions): `iam-health`, 3× `auth-envoy-san-*`, `auth-oauth-browser`, `work-connect-browser`.
- `browser-account` (`395s` / `85` checks, HTTP-only, no companions): `auth-browser-signup-setup`, `auth-provider-link-email`, `auth-profile-email-request`, `auth-profile-email-confirm`.
- `browser-protection` (`420s` / `79` checks, HTTP-only, no companions): `auth-browser-totp`, `auth-browser-password-binding`, `auth-browser-recovery-cutoff`.
- `enterprise-custody` (`505s` / `106` checks, HTTP-only, companions): `auth-browser-logout`, `auth-work-organizations`, `auth-organization-custody`.
- `enterprise-ldap` (`540s` / `217` checks, Chromium, companions): `auth-work-ldap` alone, with private fixtures seeding accounts, organizations, peers, and shared custody.

`ops/tests/k6/ci/reporting.py` (`merge_shards`) aggregates all 5 shards fail-closed without mutating raw case `run_id`s or Chromium sandbox witnesses.

## 2. Same-VM `--local-daemon` Packaging & Parallel Unpack

- `ops/tests/k6/ci/package.py` gained `--local-daemon`, which skips streaming a ~1.8 GB `images.tar.gz` (`docker save | gzip`) on same-VM `k6-e2e.yml` shards while recording `"archive_mode": "local_daemon"`, `"archive_sha256": null`, and all 4 cryptographic `image_id`s in `provenance.json` (`k6-images.yml` retains archive export).
- `ops/tests/k6/ci/image_input.py` (`allow_local_daemon=False` default) and `campaign.py:prepare()` verify each local daemon image via `docker image inspect` (`Id`, `amd64/linux`, `org.opencontainers.image.revision`, `aiforall.dev.sdk-revision`) before `kind load`.
- `package.py:prepare()` parallelizes all 4 role bundle `unpack()` calls with `ThreadPoolExecutor` and places binaries via `os.link` (falling back to `shutil.copyfile`), cutting same-VM packaging from ~5m (archive mode) and ~2m50s (sequential unpack) down to **1m54s–2m16s**.

## 3. Live Preview Findings Fixed Before Merge

During the pre-merge 5-shard live preview (`50649232244`), two real shard-isolation bugs surfaced and were fixed in `8b91e893`:

1. **Standalone `enterprise-ldap` shared custody prerequisite (`project-owned-by-organization`)**: Since PR #155, `POST /manifesto/api/projects` for an organization requires that organization's Hive custody protection to be verified (`phase == 'ready'`). Moving `auth-organization-custody` to `enterprise-custody` left `enterprise-ldap` without OpenBao Transit attached to Hive (`503`). Because `evidence.py` enforces exact `requests` cardinality on `auth-work-ldap`, modifying `managed-directory.js` would have broken cardinality parity. Fix: `custody_lab.py:prepare_shared_custody()` deploys OpenBao and activates Hive custody, and `campaign.py:seed_shared_custody_fixture()` runs a private non-catalog fixture script (`ops/tests/k6/ci/verify-shared-custody.js`) through the real browser-session gateway path, verifies `hive_custody.phase = 'ready'` in Postgres, and logs out cleanly before `run_work_ldap`.
2. **Transient GitHub `mergeable: null` race (`PR_E2E_MERGE_UNAVAILABLE`)**: When 5 shards concurrently call `GET /repos/.../pulls/<N>`, GitHub can transiently return `mergeable: null` while recomputing mergeability. Fix: `pr_qualification.py:fetch_pull()` retries up to 4 times with `(2, 4, 6)`s backoff **only** when `state == "open" and merged is False and mergeable is None` (never retrying when `mergeable is False`), covered by unit tests in `test_ci_pr_qualification.py`.

## 4. Mechanical CI Budget Gate (`ops/ci/budget_check.py`)

To prevent silent regression on future PRs and agent sessions, `ops/ci/budget_check.py` (offline <0.3s, with `--rust-only` stdlib-only mode using `tomllib`) enforces hard ceilings across k6, Rust LPT coverage shards, and CI workflow invariants:

- **k6 E2E budgets**: `K6_MAX_SHARD_TIMEOUT_SECONDS = 550`, `K6_MAX_SHARD_CHECKS = 225`, `K6_MAX_CASE_TIMEOUT_SECONDS = 540`, `K6_MAX_CASE_CHECKS = 220`, mandatory explicit assignment in `campaign.SHARD_ASSIGNMENTS`, exact match between `.github/workflows/k6-e2e.yml` matrix and `campaign.SHARDS`, and mandatory `--local-daemon`.
- **Rust coverage budgets**: `RUST_MAX_SHARD_WEIGHT = 320`, `RUST_MAX_SHARD_TARGETS = 18` per LPT shard.
- **Workflow invariants**: `CARGO_BUILD_JOBS <= 8`, no `jobs.plan` in `ci-coverage.yml`, flat DAG after `plan`, and `clippy-acquire-base` present.
- **Enforcement points**: `.githooks/pre-commit`, `ci.yml` (`plan` runs `--rust-only` on every non-docs PR; `infra-static` runs full `budget_check.py`), `k6-e2e.yml`, `AGENTS.md`, and `.agents/skills/aiforall-k6/SKILL.md`, with 5 contract tests in `ops/tests/test_ci_budget.py`.

## 5. Hosted Verification Evidence (PR #158, Commit `8b91e893`)

- **Full CI + SonarCloud (`50654046649`)**: **46/46 executed jobs `success`** in **14m58s** (`Workflow security` `50654046480` and `CodeQL` `50654046463` also `success`).
- **Live 5-shard `k6-e2e.yml` preview (`50654659815`)**: **7/7 jobs `success`**:
  - `enterprise-custody`: **9m49s (`589s`)** (previously inside 19m36s `enterprise-work`).
  - `transport-oauth` (now including `work-connect-browser`): **10m00s (`600s`)** (down from 13m25s without `work-connect-browser`).
  - `browser-protection`: **10m56s (`656s`)** (previously inside 16m46s `browser-account`).
  - `browser-account`: **11m06s (`666s`)** (down from 16m46s).
  - `enterprise-ldap`: **17m24s (`1044s`)** (down from 19m36s `enterprise-work`, `-2m12s`).
  - `Merge 5 Kind shards`: **18s**; `Verify PR current`: **6s**.
- **Remaining optimization lever**: 4 of 5 shards run in **9m49s–11m06s**. `enterprise-ldap` remains at 17m24s because `auth-work-ldap` is still one monolithic 217-check Chromium scenario; lowering its tail under ~11m requires splitting `auth-work-ldap` into two catalog scenarios (LDAP/SAML/OIDC federation vs. SCIM/managed directory) in a future PR, while `budget_check.py` prevents it from growing any further.

## Related Pages

- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]]
- [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|CI Acceleration P1–P6 & Hosted Benchmark (PR #157)]]
- [[projects/aiforall/concepts/e2e-allure-pages-reporting|E2E Ubuntu — Allure et Pages sans faux vert]]
- [[projects/aiforall/aiforall|oodhive]]
