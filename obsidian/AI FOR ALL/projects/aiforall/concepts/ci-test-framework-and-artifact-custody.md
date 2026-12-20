---
title: >-
  CI Test Orchestration Framework and Attested Artifact Custody
category: concepts
tags: [testing, ci, k6, security, ops]
sources:
  - docs/guides/ci-test-framework-and-artifacts.md
  - docs/guides/ci-cache-and-service-lanes.md
  - ops/ci/pipeline.py
  - ops/ci/pr_scope.py
  - ops/ci/reports.py
  - ops/tests/k6/ci/artifacts.py
  - ops/tests/k6/ci/package.py
  - ops/tests/k6/ci/campaign.py
  - ops/tests/k6/ci/reporting.py
  - .github/workflows/ci.yml
  - .github/workflows/ci-coverage.yml
  - .github/workflows/k6-e2e.yml
summary: >-
  Why oodhive uses a custom receipt-driven CI/k6 test framework instead of actions/cache or nextest, and how 4 artifact families verify digests before unzip.
provenance:
  extracted: 0.90
  inferred: 0.10
  ambiguous: 0.00
created: 2026-12-20T10:30:00Z
updated: 2026-12-20T10:30:00Z
---

# CI Test Orchestration Framework and Attested Artifact Custody

oodhive orchestrates Rust coverage shards, selective pull-request scopes, Clippy base-branch regression checks, and hosted 3-shard Kind E2E campaigns through a custom Python framework (`ops/ci/` and `ops/tests/k6/ci/`) rather than standard `actions/cache` `target/` sharing or `cargo-nextest` process-per-test splitting.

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
- **Retrieval & qualification**: `merge-coverage` downloads `lcov-*-*-*-a*` (`digest-mismatch: error`), cross-checks live run job statuses (`jobs?filter=all`), always emits `coverage-diagnostic-a<attempt>` for debugging, and emits `lcov-a<attempt>` (`full`) or `pr-selected-coverage-a<attempt>` (`selective` PR) **only** when every selected partition succeeded (`test_status == 0`). `sonar` consumes the exact exported `artifact_id` and never falls back to diagnostic coverage.

### 3. Non-Instrumented k6 Binary & Web Bundles (`k6-binaries-<role>-<run_id>-<attempt>`)

- **Producers**: `build-iam` (`iam`), `build-oauth` (`oauth`), `build-ext-authz` (`ext-authz`), `build-monolith` (`recovery`, bundling `oodhive-monolith`, `hive-service`, `telegraph-service`, `manifesto-service`, `work-connect-service`, `sentinel-sync`, and migrations), plus `web` (`aiforall-web` + `dist/` + `source-revision`). On selective PRs, `pr_scope.py` prunes the five redundant non-producer service builds while retaining these four producer builds.
- **Retrieval & parallel packaging**: `artifacts.py` (`push`) or `pr_qualification.py acquire` (`/k6-e2e`, after live collaborator write-permission and two-parent `verify-tree` checks) downloads all role zips in parallel (`ThreadPoolExecutor`), verifies API `sha256:` digests before extraction, and validates `aiforall.k6-binaries/v2` ELF headers (rejecting LLVM coverage instrumentation or forbidden `RUSTFLAGS`/`CARGO_PROFILE_*`). `package.py` builds the four Docker images and runs `--network none` `ldd -v` ABI probes concurrently, streams `images.tar.gz` via `gzip -1 -n`, and proves probe teardown (`cleanup.py`) before `campaign.py` loads all four images in one `kind load docker-image` call.

### 4. Three-Shard Kind E2E Evidence (`k6-e2e-shard-<shard>-<run_id>-<attempt>`)

- **Disjoint catalogue partition (`campaign.py:shard_cases`)**:
  - `transport-oauth`: `iam-health`, `iam-mtls-san` (with TLS SAN restoration), `auth-oauth-browser` (Chromium), and `auth-browser-signup-setup` (publishes the signup case receipt).
  - `browser-account`: seeds local signup accounts via `seed_browser_accounts_fixture(publish_case=False)` and runs `auth-provider-link-email`, `auth-profile-email-request`, `auth-profile-email-confirm`, `auth-browser-password-binding`, `auth-password-recovery-cutoff`, and `auth-browser-totp`.
  - `enterprise-work`: seeds local signup accounts (`publish_case=False`), runs `work-connect-browser` (Chromium), `auth-browser-logout`, `auth-work-organizations`, and `auth-work-ldap` (Chromium across OpenLDAP Orion/Nova, SimpleSAMLphp Lyra, and Dex Vega).
- **Non-mutating shard merge (`reporting.py merge-shards`)**: Each Kind VM generates its own unpredictable 128-bit `run_id`, embedded inside `cases/<case>.json` and Chromium sandbox witnesses (`browser.json`). In `jobs.report`, `merge_shards` verifies that all three shards are present, attest identical `(harness_sha, target_sha, sdk_sha, packaging_sha, images, tools)`, passed `cleanup.json` (`owned_running == 0`), and delivered every catalogue case file. Rather than rewriting raw `run_id` fields, `merge_shards` copies raw case receipts untouched and records `case_run_ids: {case: shard_run_id}` in the unified `report.json` so `reporting.py project` validates each summary and Chromium witness against its originating shard's `run_id`.

## Related Pages

- [[projects/aiforall/references/ci-acceleration-p1-p6-20261220|CI Acceleration P1–P6 & Hosted Benchmark (PR #157)]]
- [[projects/aiforall/concepts/e2e-allure-pages-reporting|E2E Ubuntu — Allure et Pages sans faux vert]]
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)]]
- [[projects/aiforall/skills/testing-k6-fixture-first|k6 : IaC et fixtures d'abord]]
- [[projects/aiforall/aiforall|oodhive]]
