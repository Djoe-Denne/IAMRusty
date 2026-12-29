---
title: >-
  CI Test Orchestration Framework and Attested Artifact Custody
category: concepts
tags: [testing, ci, k6, security, ops]
sources:
  - ops/tests/k6/ci/README.md
  - docs/contracts/enterprise-delivery.md
  - docs/guides/ci-test-framework-and-artifacts.md
  - docs/guides/ci-cache-and-service-lanes.md
  - ops/ci/artifact_download.py
  - ops/ci/budget_check.py
  - ops/ci/preflight.py
  - ops/tests/k6/tests/test_goja_dpop_protocol.py
  - ops/ci/pipeline.py
  - ops/ci/pr_scope.py
  - ops/ci/reports.py
  - ops/tests/k6/ci/artifacts.py
  - ops/tests/k6/ci/package.py
  - ops/tests/k6/ci/campaign.py
  - ops/tests/k6/ci/reporting.py
  - ops/tests/k6/lib/summary.js
  - ops/tests/k6/tests/test_scenario_k6_contract.py
  - .github/workflows/ci.yml
  - .github/workflows/ci-coverage.yml
  - .github/workflows/k6-e2e.yml
summary: >-
  Trace five build inputs through seven isolated k6 shards, continue-on-failure diagnostics, and attested artifact checks. Pair deployed results with five Playwright shards and the exact PR revision.
provenance:
  extracted: 0.90
  inferred: 0.10
  ambiguous: 0.00
created: 2026-12-20T10:30:00Z
updated: 2026-12-30
---

# CI Test Orchestration Framework and Attested Artifact Custody

oodhive coordinates Rust coverage, selective pull-request builds, Clippy base comparisons and seven hosted Kind shards through `ops/ci/` and `ops/tests/k6/ci/`. `ops/ci/budget_check.py` checks the assignment and limits before execution. The five Playwright shards independently exercise Web journeys against the contract Twin.

## Why Not Standard Actions Caches or `cargo-nextest`?

- **Cache-poisoning barrier (`zizmor` + GitHub Pages)**: `.github/workflows/ci.yml` deploys sanitized E2E Allure reports via `actions/deploy-pages`. Mutable `actions/cache` or `Swatinem/rust-cache` `target/` archives inside a Pages-publishing workflow create a cross-run cache-poisoning surface rejected by `zizmor`. Instead, object compilation uses content-addressed `sccache` over the GHA v2 protocol (`cache-targets: "false"`, normalized across checkouts by `SCCACHE_BASEDIRS`), while cross-VM outputs travel exclusively as **immutable GitHub Actions run artifacts** bound to cryptographic receipts.
- **Whole-target `libtest` fixture isolation**: 141 integration test targets across [[projects/iamrusty/iamrusty]], [[projects/manifesto/manifesto]], [[projects/hive/hive]], and [[projects/telegraph/telegraph]] rely on in-process `serial_test` (`#[serial]`, without `file_locks`) and per-binary `OnceLock` testcontainers. Spawning one OS process per test function would defeat in-process mutexes and multiply container churn (see [[projects/aiforall/concepts/testcontainers-resource-churn]]). Keeping whole-target `libtest` execution preserves fixture guarantees while eliminating tail latency through **weighted Longest-Processing-Time (`lpt_partition`) bin-packing**, **single-command multi-package `cargo llvm-cov` batching**, and **`[profile.dev.package]` pure-Rust crypto optimization** (`argon2`, `rsa`, `num-bigint*`, `pbkdf2`, `scrypt` at `opt-level = 3`). ^[inferred]
- **No Cargo inside hosted Kind E2E**: Hosted E2E (`k6-e2e.yml`, including `/k6-e2e` PR comment qualification) never runs `cargo`, preventing untrusted PR build scripts from executing in the control plane and avoiding duplicate compilation.

> [!important] Four-Step Artifact Custody Rule
> Every cross-VM artifact consumer in `ops/ci/` and `ops/tests/k6/ci/` enforces four checks in order:
> 1. **Producer receipt at creation** binding `(GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, source_sha, policy/toolchain hashes, payload hashes)`.
> 2. **Archive SHA-256 digest check before unzipping** (`"sha256:" + sha256(zip) == api_item["digest"]` or `actions/download-artifact` `digest-mismatch: error`).
> 3. **Closed archive structure inspection** (exact filename allowlist, regular file modes only, no symlinks, no `..`, bounded uncompressed bytes).
> 4. **Inner receipt cross-check** against live workflow context and local toolchain/policy files. Any mismatch fails closed.

## The Four Attested Artifact Families

### 1. PR Base Clippy Reuse (`clippy-a<attempt>`)

- **Problem**: `ops/ci/clippy_regressions.py` blocks any new Clippy warning anywhere in the analyzed Rust scope by comparing the PR merge against `pull_request.base.sha`. Compiling the workspace twice per PR cost ~9–10 minutes.
- **Retrieval & verification**: `ops/ci/reports.py clippy-acquire-base` queries the GitHub API for `event=push&branch=master&head_sha=<base.sha>` runs of `ci.yml`, downloads `clippy-a<attempt>` through `_SafeArtifactRedirect` (allowing only GitHub/Azure Blob hosts and stripping `Authorization`/`Cookie` on cross-origin redirect), verifies the API `sha256:` zip digest before parsing, enforces the exact 4-file `CLIPPY_FILES` allowlist, and checks `clippy-receipt.json` (`GITHUB_SHA == base_sha`, `report_sha256`, `.cargo/config.toml` `policy_sha256`, `rust-toolchain.toml` `toolchain_sha256`, `package_args == ["--workspace"]`, and terminal `build-finished` compiler records).
- **Fallback**: On miss or toolchain/policy edits, `ci.yml` falls back transparently to compiling `.tmp/ci-clippy-base` locally, sharing object hits with `$GITHUB_WORKSPACE` via `SCCACHE_BASEDIRS`.

### 2. LPT Coverage Shards (`lcov-<service>-<lane>-<index>-a<attempt>`)

- **Root matrix emission**: Root `plan` (`pipeline.py:matrices_for_scope`) emits the LPT shard matrices directly into `ci-coverage.yml` (`iam`: 5 integration shards, `telegraph`: 4, `hive`: 3, `manifesto`: 4), eliminating nine intermediate sub-plan VMs.
- **Resilient retrieval & qualification**: `merge-coverage` uses `ops/ci/artifact_download.py` instead of bursty `actions/download-artifact` calls over `lcov-*-*-*-a*`. It deduplicates to the highest non-expired attempt per `(service, lane, shard)` partition (cutting rerun downloads in half while preserving inherited attempt-1 successes), downloads with `max_workers=2` and bounded retry (`2s / 5s / 10s`) on transient GitHub backend `HTTP 500/502/503/504/429` errors (`Failed to generate URL to download artifact`), strips `Authorization`/`Cookie` on Azure Blob redirects, and verifies API `sha256:` digests and exact `{name}/{partition}.{json,info}` ZIP members before extracting. `pipeline.py aggregate` then cross-checks live run job statuses (`jobs?filter=all`), always emits `coverage-diagnostic-a<attempt>` for debugging, and emits `lcov-a<attempt>` (`full`) or `pr-selected-coverage-a<attempt>` (`selective` PR) **only** when every selected partition succeeded (`test_status == 0`). `sonar` consumes the exact exported `artifact_id` and never falls back to diagnostic coverage.

### 3. Non-Instrumented k6 Binary & Web Bundles (`k6-binaries-<role>-<run_id>-<attempt>`)

- **Producers**: `build-iam` (`iam`), `build-oauth` (`oauth`), `build-ext-authz` (`ext-authz`), `build-monolith` (`recovery`, bundling `oodhive-monolith`, `hive-service`, `telegraph-service`, `manifesto-service`, `work-connect-service`, `sentinel-sync`, and migrations), plus `web` (`aiforall-web` + `dist/` + `source-revision`). On selective PRs, `pr_scope.py` prunes the five redundant non-producer service builds while retaining these four producer builds.
- **Automatic parallel PR E2E (`PR #184`)**: In `ci.yml`, `k6-e2e` runs automatically both on `push` to `master` **and** on same-repo `pull_request` events targeting `master` as soon as all five producer builds succeed—executing all six Kind shards in parallel with `web-e2e` and coverage without requiring a post-CI `/k6-e2e` comment round-trip. Fork PRs, docs-only PRs, and narrow single-service PRs remain strictly excluded; GitHub Pages publication (`e2e-pages-stage` / `e2e-pages`) stays strictly `push` to `master` only. `artifacts.py` (`internal_pr_ci_source` + `validate_run(event="pull_request")`), `runtime.py`, and `campaign_browser.py` enforce same-repo identity, exact run/attempt/head SHA bindings, and immutable artifact digests while allowing bounded transient `5xx/429` download retries inside `GitHub.download()` (keeping admission metadata queries single-shot).
- **Retrieval & parallel packaging**: `artifacts.py` (`push` / internal `pull_request`) or `pr_qualification.py acquire` (`/k6-e2e`, after live collaborator write-permission, bounded transient `mergeable: null` retry, and two-parent `verify-tree` checks) downloads all role zips in parallel (`ThreadPoolExecutor`), verifies API `sha256:` digests before extraction, and validates `aiforall.k6-binaries/v2` ELF headers (rejecting LLVM coverage instrumentation or forbidden `RUSTFLAGS`/`CARGO_PROFILE_*`). `package.py` unpacks all 4 role bundles in parallel (`os.link` with `shutil.copyfile` fallback), builds the four Docker images and runs `--network none` `ldd -v` ABI probes concurrently, supports same-VM `--local-daemon` packaging (skipping the ~1.8 GB `images.tar.gz` export/load while still verifying exact `image_id`s and OCI labels via `docker image inspect`), and proves probe teardown (`cleanup.py`) before `campaign.py` loads all four images in one `kind load docker-image` call.

### 4. Seven-shard Kind E2E evidence (`k6-e2e-shard-<shard>-<run_id>-<attempt>`)

- **Disjoint catalogue partition (`campaign.py:SHARD_ASSIGNMENTS`)**:
  - `transport-oauth` (Chromium, no companions): `iam-health`, 3× `auth-envoy-san-*` (with TLS SAN restoration), `auth-oauth-browser`, and `work-connect-browser`.
  - `browser-account` (HTTP-only, no companions): `auth-browser-signup-setup`, `auth-provider-link-email`, `auth-profile-email-request`, and `auth-profile-email-confirm`.
  - `browser-protection` (HTTP-only, no companions): `auth-browser-totp`, `auth-browser-password-binding`, and `auth-browser-recovery-cutoff` (seeds accounts via `seed_browser_accounts_fixture`).
  - `enterprise-custody` (HTTP-only, companions): `auth-browser-logout`, `auth-work-organizations`, and `auth-organization-custody`.
  - `enterprise-ldap` (Chromium, companions): `auth-work-ldap` alone, with private fixtures seeding accounts, organizations, peers, and verified `shared` Hive custody (`seed_shared_custody_fixture` + `verify-shared-custody.js`) so exact scenario request cardinality stays unchanged.
  - `enterprise-ad` (Chromium, companions): `auth-work-ad-contract` uses a non-root Samba AD domain, independent OpenLDAP directory and Kerberos-backed Dex. The parent correlates directory binds, HTTP ticket issuance, challenged callbacks, ticket withdrawal and sealed imports with writer outcomes.
  - `account-lifecycle` (HTTP-only, companions + shared custody): `auth-account-lifecycle` (`STORY-015`..`STORY-019`, ADR 0425, 16 checks, 81 exact requests) and `auth-instant-revocation`.
- **Continue-on-failure diagnostics & deterministic anti-fail-fast guard (PR #201):** `ops/tests/k6/lib/summary.js` (`createFailureTracker`) emits a strictly sanitized `{declared_check: http_status_int}` sidecar (`summary.json.failures.json`, zero PII/tokens/bodies). `campaign.py` continues independent cases in a shard after a failure (marking only unmet prerequisite dependents `skipped_due_to_prerequisite`) and prints itemized stdout failures; `reporting.py` annotates every failed check with `(HTTP <code>)` and exact `requests=<got> (expected <N>)`. `ops/tests/k6/tests/test_scenario_k6_contract.py` mechanically bans `record(..., true)` inside `observe()`, locks shrinking ceilings on legacy scenarios, and caps new scenarios at `<= 3` fatal prerequisites. See [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|PR #201 delivery & k6 diagnostics]].
- **Shard merge (`reporting.py merge-shards`)**: Each VM issues its own `run_id`. Check all seven receipts against the same source, SDK, packaging recipe and five artifact IDs and digests. Preserve each runner's image identities and the mapping from case to originating run. Each scenario must appear once with all named checks, exact request count and successful child cleanup. Require certificate restoration, seven successful campaign cleanups, seven packaging cleanups and a final live PR revision check.
- **Mechanical CI budget gate (`ops/ci/budget_check.py`)**: Enforced in `.githooks/pre-commit`, `ci.yml` (`plan` `--rust-only` + `infra-static` full), and `k6-e2e.yml` so future PRs cannot silently exceed k6 shard/case ceilings (`550s` / `225` checks per shard, `540s` / `220` per case), Rust LPT shard budgets (`320` weight / `18` targets), or workflow performance invariants (`CARGO_BUILD_JOBS <= 8`, flat DAG, `--local-daemon`).
- **Fast local preflight Goja/DPoP guard (`ops/ci/preflight.py`, PR #184)**: Whenever `ops/tests/k6/`, `workers/ext-authz/`, `crates/browser-session-proof/`, or `services/IAMRusty/` changes, `preflight.py` selectively runs `k6-node-tests` (~0.7s) and `ops/tests/k6/tests/test_goja_dpop_protocol.py` (~1.5s, executing the real local `k6` Goja runtime against a loopback stdlib HTTP verifier with zero Docker or Kind, skipped cleanly when `k6` is absent) to catch Goja map-key reordering, UTF-8 encoding, and bodyless `DELETE` `payload_hash` regressions locally before pushing (0.0s overhead on unrelated edits).

## Related Pages

- [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|Account Lifecycle Delivery (STORY-015..019), Rustls mTLS & k6 Diagnostics (PR #201)]]
- [[projects/aiforall/references/security-review-hardening-20261223|Post-Fortress Security Review Hardening (PR #183, PR #184 & rustycog #14)]]

- [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023: deployed evidence and limits]]
- [[projects/aiforall/references/ci-k6-5shards-and-budget-gate-20261220|k6 5-Shard Rebalance, Local-Daemon Packaging & Mechanical CI Budget Gate (PR #158)]]
- [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|CI Acceleration P1–P6 & Hosted Benchmark (PR #157)]]
- [[projects/aiforall/concepts/e2e-allure-pages-reporting|E2E Ubuntu — Allure et Pages sans faux vert]]
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)]]
- [[projects/aiforall/skills/testing-k6-fixture-first|k6 : IaC et fixtures d'abord]]
- [[projects/aiforall/aiforall|oodhive]]
