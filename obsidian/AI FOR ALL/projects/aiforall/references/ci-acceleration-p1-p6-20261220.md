---
title: >-
  CI Acceleration P1–P6, Attested Base Clippy Reuse, and 3-Shard Kind E2E (PR #157)
category: reference
tags: [testing, ci, k6, sonar, ops]
sources:
  - docs/guides/ci-test-framework-and-artifacts.md
  - docs/guides/ci-cache-and-service-lanes.md
  - ops/tests/k6/ci/README.md
  - ops/ci/pipeline.py
  - ops/ci/pr_scope.py
  - ops/ci/reports.py
  - ops/tests/k6/ci/campaign.py
  - ops/tests/k6/ci/reporting.py
  - services/IAMRusty/tests/support/password_recovery_replica_qualification.rs
  - Cargo.toml
summary: >-
  P1–P6 CI restructuring in PR #157 cut full 46-job monorepo CI + Sonar from ~28m to 17m28s and IAM's max shard from 14m36s to 6m33s while surfacing a 50ms checkpoint spacing interaction.
provenance:
  extracted: 0.92
  inferred: 0.08
  ambiguous: 0.00
created: 2026-12-20T10:30:00Z
updated: 2026-12-20T10:30:00Z
---

# CI Acceleration P1–P6, Attested Base Clippy Reuse, and 3-Shard Kind E2E (PR #157)

This reference records the six pipeline and test-framework optimizations delivered in `Djoe-Denne/IAMRusty#157` (`perf/ci-acceleration-p1-p6`), the forensic interaction uncovered when Argon2 reached production speed inside integration tests, and the hosted timings measured on GitHub's standard `ubuntu-24.04` 4-vCPU runners (20-VM personal concurrency cap).

For the architectural model of the framework and its four artifact custody flows, see [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]].

## 1. Delivered Changes (`P1`–`P6`)

- **P1 — DAG flattening, sub-VM elimination & PR build pruning**:
  - Decoupled `test-*`, `build-*`, `clippy`, `ext-authz-unit`, and `apparatus-p0` from `fmt` and `build-*` in `.github/workflows/ci.yml` so coverage shards and Clippy start immediately after `plan`.
  - Emitted shard matrices directly from root `plan` (`plan.outputs.matrices`) into `.github/workflows/ci-coverage.yml`, removing nine `Discover complete test-target partitions` (`jobs.plan`) sub-VMs per run.
  - Pruned the five redundant non-bundle service builds (`telegraph`, `hive`, `manifesto`, `work-connect`, `sentinel-sync`) on pull requests while preserving all four `/k6-e2e` producer builds (`iam`, `oauth`, `ext-authz`, `monolith`) on PRs and all nine builds on `push` (`master`).
- **P2 — Hybrid selective PR scope & Cargo closure separation**:
  - Admitted regular non-instruction `.md` files, `.sql` migrations/queries, and `web/**` edits inside selective PR runs (`ops/ci/pr_scope.py`) instead of forcing 57-job `full` runs.
  - Separated operational `runtime_consumers` (`runtime_advisory`) from Cargo compile/dev-dependency `integration` suites so internal `IAMRusty` changes no longer trigger WireMock-isolated shards of `Hive`, `Telegraph`, and `Manifesto`.
  - Anchored `web/**`-only PRs on lightweight `readiness` coverage (`1m52s`) + `web` smoke (`3m56s`) so `merge-coverage` and `sonar` still evaluate Web Quality Gates without compiling uninvolved backend suites.
- **P3 — `[profile.dev.package]` crypto optimization & `CARGO_BUILD_JOBS=6`**:
  - Added `opt-level = 3` (`argon2`, `rsa`, `num-bigint-dig`, `num-bigint`, `crypto-bigint`, `pbkdf2`, `scrypt`) and `opt-level = 2` (`sha2`, `p256`, `ed25519-dalek`) under `[profile.dev.package]` in `Cargo.toml`, satisfying `ops/tests/k6/ci/binaries.py` (which forbids `CARGO_PROFILE_*` env vars and `RUSTFLAGS`).
  - Overrode Windows workstation `jobs = 24` (`.cargo/config.toml`) with `CARGO_BUILD_JOBS: "6"` across 4-vCPU Linux GitHub runners.
- **P4 — Weighted LPT shard balancing, batched `cargo llvm-cov` & background LocalStack pull**:
  - Replaced `sha256 % N` modulo sharding (which placed 20/48 IAM targets including `auth_totp` and `auth_password_reset` into `iam / tests / 2` at `14m36s`) with deterministic Longest-Processing-Time (`lpt_partition`) bin-packing across balanced shard counts (`iam`: 5 shards all weighted `252–254`, `telegraph`: 4, `hive`: 3, `manifesto`: 4).
  - Batched conflict-free `--package` and `--test` flags into a single `cargo llvm-cov` invocation per shard instead of relinking once per package.
  - Overlapped `nohup docker pull --quiet localstack/localstack:3.0.2` in the background during `setup-rust`/`apt-get` on SQS-capable services only (`iam`, `telegraph`, `hive`, `manifesto`).
- **P5 — Attested `base.sha` Clippy artifact reuse & `SCCACHE_BASEDIRS`**:
  - Added `ops/ci/reports.py clippy-acquire-base` to reuse immutable `push/master` `clippy-a<attempt>` artifacts matching `pull_request.base.sha` after verifying GitHub API `sha256:` zip digest, `clippy-receipt.json`, `.cargo/config.toml`, and `rust-toolchain.toml` hashes (zero `actions/cache` poisoning surface, transparent local `.tmp/ci-clippy-base` fallback on miss), and normalized workspace-absolute `manifest_path` resolution in `pr_scope.py:project_path`.
  - Exported `SCCACHE_BASEDIRS=$GITHUB_WORKSPACE/.tmp/ci-clippy-base:$GITHUB_WORKSPACE` in `.github/actions/setup-compiler-cache/action.yml`.
- **P6 — Parallel k6 acquisition/packaging & 3-shard Kind E2E matrix**:
  - Parallelized bundle downloads (`artifacts.py`), 4-role Docker image builds + `ldd -v` ABI probes, and streaming `gzip -1 -n` image archives (`package.py`); batched `kind load docker-image` and companion Deployment creation (`campaign.py`, `recovery_mesh.py`).
  - Sharded `.github/workflows/k6-e2e.yml` (`jobs.e2e`) across `transport-oauth`, `browser-account`, and `enterprise-work`, aggregated fail-closed without mutating raw case `run_id`s by `jobs.report` (`reporting.py merge-shards` + `project`).

## 2. Forensic Finding During Hosted Qualification (`SessionCheckpoint` 50 ms Spacing)

- **Observed failure on cold-cache run `50609812505`**: 43/44 executed jobs passed green in `16m09s`, including instant `clippy-acquire-base` reuse (`Reused verified master Clippy artifact from run 50600464326 attempt 1`), except `password_recovery_replica::recovery_commit_reaches_real_pg15_subscriber` in `Coverage (IAMRusty) / iam / tests / 1`, which panicked at `services/IAMRusty/tests/support/password_recovery_replica_qualification.rs:76` (`left: 503, right: 204`).
- **Root cause**:
  - `SessionCheckpoint` (`services/IAMRusty/http/src/handlers/session_checkpoint.rs:19`) enforces `CHECKPOINT_SPACING = 50ms` between consecutive `POST /internal/auth/session-liveness/checkpoint` probes, returning `503 SERVICE_UNAVAILABLE` inside 50 ms.
  - `rollback_pause_resume` issued `commit_checkpoint` #1 (`after_rollback`), paused logical subscription apply, executed `POST /api/auth/password/reset-confirm` (which hashes the new password with Argon2id), and immediately issued `commit_checkpoint` #2 (`after_reset`).
  - Under unoptimized debug `argon2` (`opt-level = 0`), Argon2id took ~380 ms, masking the 50 ms spacing window. With P3 (`argon2` `opt-level = 3`, matching `--release`), `reset-confirm` completed in ~14 ms, so `commit_checkpoint` #2 arrived ~24 ms after #1 and tripped `reserve_dispatch()` (`503`). ^[inferred]
- **Fix**: Added an explicit 60 ms pacing sleep at the entry of the `commit_checkpoint` test helper (`767f146b`) so consecutive test probes respect `SessionCheckpoint`'s 50 ms contract independently of Argon2 CPU time.

## 3. GitHub Actions Trigger Scope Rule (PR Merge Ref vs. Default Branch)

- `on: pull_request` workflows (`ci.yml`, `ci-coverage.yml`, `workflow-security.yml`) execute YAML and `ops/ci/*.py` directly from `refs/pull/<N>/merge`, so P1, P3, P4, and P5 took effect immediately on PR #157 (while P2 intentionally classified PR #157 itself as `full` because `.github/workflows/**` and root `Cargo.toml` changed).
- `on: issue_comment` workflows (`k6-e2e-pr.yml` -> `k6-e2e.yml` for `/k6-e2e`) always execute their workflow YAML and trusted control plane (`ops/tests/k6/ci/*.py` at `ref: ${{ github.sha }}`) from `master`, activating P6 for `/k6-e2e` upon merge to `master` (or via manual `workflow_dispatch` targeting the branch).

## 4. Hosted Verification Evidence (PR #157, Run `50611464888`, Warm `sccache`)

- **Overall `full` monorepo CI + SonarCloud (`50611464888`)**: **46/46 executed jobs `success`** (8 non-producer/Pages jobs `skipped`), **`17m28s` (`1048s`) total wall-clock** vs. **~28m baseline** (**-38%**, despite saturating GitHub's 20-VM personal plan queue).
- **Workflow security (`50611464695`, `zizmor`)**: `success` (`13s`).
- **IAMRusty shards**: `4m31s`, `5m35s`, `5m51s`, `6m12s`, `6m33s` (`unit`: `2m52s`) vs. `14m36s` prior max shard (**-55%**).
- **Manifesto shards**: `3m53s`, `3m58s`, `4m36s`, `4m49s` (`unit`: `2m46s`) vs. `11m+` prior.
- **Telegraph shards**: `3m42s`, `4m09s`, `4m28s`, `4m40s` (`unit`: `2m20s`).
- **Hive shards**: `2m47s`, `3m25s`, `3m40s` (`unit`: `2m18s`).
- **Clippy (`--workspace`)**: `7m10s` (`clippy-acquire-base` reused `master` artifact in < 2s; 0 regressions).
- **Gates**: `Merge coverage` `42s` (`authoritative=true`), `SonarCloud` `1m42s` (Quality Gate `pass`), `CI scope and result` `7s` (`pass`).

## Related Pages

- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]]
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)]]
- [[projects/aiforall/concepts/e2e-allure-pages-reporting|E2E Ubuntu — Allure et Pages sans faux vert]]
- [[projects/aiforall/aiforall|oodhive]]
