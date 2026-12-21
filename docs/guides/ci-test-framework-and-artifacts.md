# CI Test Orchestration Framework and Attested Artifact Pipeline

This guide explains how oodhive's custom Python CI and E2E test orchestration framework (`ops/ci/` and `ops/tests/k6/ci/`) plans execution scopes, balances shards, exchanges artifacts across isolated GitHub Actions VMs, and enforces fail-closed provenance without mutable caches.

For compiler caching (`sccache` GHA v2) and service inventory registration (`.github/ci/inventory.json`), see [CI compiler caching and service-local test lanes](ci-cache-and-service-lanes.md). For scenario-level k6 fixtures, see [`ops/tests/k6/ci/README.md`](../../ops/tests/k6/ci/README.md).

---

## 1. Why a Custom Test Framework Instead of Off-the-Shelf Actions?

GitHub Actions workflows commonly rely on `actions/cache` (or `Swatinem/rust-cache`) to share `target/` directories, modulo matrix splits to shard tests, and second `cargo build` passes inside E2E jobs. Three hard constraints in this repository rule out that standard pattern:

1. **Zero `actions/cache` target sharing (`zizmor` cache-poisoning boundary)**:
   `.github/workflows/ci.yml` hosts the GitHub Pages publication pipeline (`actions/deploy-pages`) for sanitized E2E Allure reports. Allowing PR or branch jobs to read and write mutable `target/` or report caches in a workflow that also deploys Pages opens a cache-poisoning vector flagged by `zizmor` (`workflow-security.yml`). Instead:
   - Object-level compiler caching uses **pinned `sccache` over the GHA v2 backend** (`cache-targets: "false"`), where every object file is content-addressed by compiler inputs and normalized across checkouts via `SCCACHE_BASEDIRS`.
   - Cross-job binary, LCOV, Clippy, and E2E transfers use **immutable GitHub Actions run artifacts**, bound to an explicit `(run_id, run_attempt, source_sha)` receipt and verified against GitHub's REST API `sha256:` archive digest **before** unzipping.
2. **Whole-target `libtest` isolation vs. `cargo-nextest` process-per-test**:
   Across `IAMRusty` (64), `Manifesto` (41), `Hive` (20), and `Telegraph` (16), **141 integration test targets** coordinate shared database state and container lifecycle through in-process `serial_test` (`#[serial]`, without `file_locks`) and per-binary `OnceLock` testcontainers. Spawning one OS process per test function breaks in-process `#[serial]` mutexes and multiplies container startups. Keeping whole-target `libtest` execution preserves 100% fixture isolation while eliminating slow shards through:
   - **Weighted Longest-Processing-Time (`lpt_partition`) bin-packing** (`ops/ci/pipeline.py`) instead of `sha256 % N` modulo hashing.
   - **Conflict-free multi-package `cargo llvm-cov` batching** (one Cargo compile/link pass per shard instead of up to six sequential Cargo invocations).
   - **`[profile.dev.package]` pure-Rust crypto optimization** (`argon2`, `rsa`, `num-bigint-dig`, `num-bigint`, `crypto-bigint`, `pbkdf2`, `scrypt` at `opt-level = 3`; `sha2`, `p256`, `ed25519-dalek` at `opt-level = 2` in `Cargo.toml`), bringing Argon2id hashing from ~380 ms (debug `opt-level = 0`) down to ~14 ms (production speed) inside debug/coverage test binaries.
3. **Zero Cargo compilation inside hosted Kind E2E (`ops/tests/k6/ci/`)**:
   Hosted Kind E2E runs on disposable `ubuntu-24.04` VMs — including opt-in `/k6-e2e` qualification on pull requests (`on: issue_comment`). Running `cargo` inside E2E would both double compilation wall-clock time and execute PR build scripts / proc-macros in the control plane. Instead, E2E consumes **attested non-instrumented binary bundles** already produced by the `build-*` jobs of the exact CI attempt under test.

---

## 2. Pipeline Topology and Selective PR Planning

```mermaid
flowchart TD
    Plan["plan (pr_scope.py + pipeline.py)<br/>Emits selection + LPT shard matrices"]
    Fmt["fmt (cargo fmt --check)"]
    Clippy["clippy<br/>HEAD lint + clippy-acquire-base (master artifact)"]
    Builds["4 k6 Producer Builds on PRs<br/>(iam, oauth, ext-authz, monolith)<br/>9 builds on master push"]
    Cov["9 Direct Coverage Matrices (ci-coverage.yml)<br/>No sub-plan VMs; background LocalStack pull;<br/>batched cargo llvm-cov"]
    WebE2E["web-e2e: 4 Playwright shards"]
    WebCov["web-coverage: Vitest + browser merge -> web-coverage-admission"]
    WebSmoke["web (Envoy smoke + k6-binaries-web bundle)"]
    MergeCov["merge-coverage (pipeline.py aggregate)"]
    Sonar["sonar (SonarCloud Quality Gate)"]
    Status["status (reports.py status — required gate)"]
    K6Shards["k6-e2e: 6 Parallel Kind Shards (--local-daemon)<br/>transport-oauth | browser-account | browser-protection | enterprise-custody | enterprise-ldap | enterprise-ad"]
    K6Report["k6-e2e: report<br/>reporting.py merge-shards + project + Allure"]

    Plan --> Fmt
    Plan --> Clippy
    Plan --> Builds
    Plan --> Cov
    Plan --> WebE2E
    WebE2E --> WebCov
    Plan --> WebSmoke
    Cov --> MergeCov
    MergeCov --> Sonar
    Clippy --> Sonar
    WebCov --> Sonar
    WebSmoke --> Sonar
    Fmt --> Status
    Clippy --> Status
    Builds --> Status
    MergeCov --> Status
    Sonar --> Status
    WebSmoke --> Status
    WebE2E --> Status
    WebCov --> Status
    Builds --> K6Shards
    WebSmoke --> K6Shards
    K6Shards --> K6Report
```

### Root planning (`ops/ci/pr_scope.py` and `ops/ci/pipeline.py`)

1. **Two-parent merge verification (`_merge_actual_base`)**:
   On `pull_request`, GitHub checks out the synthetic merge commit (`refs/pull/<N>/merge`). `pr_scope.py` verifies that `HEAD` is a two-parent merge commit whose second parent is `pull_request.head.sha`, whose first parent descends from `pull_request.base.sha`, and whose merged tree matches `git merge-tree`. Diffs and changed line ranges are computed against the effective first parent so files reverted relative to a moved base branch cannot escape analysis.
2. **Execution modes**:
   - **`docs` (`docs-only`)**: When every changed path is an ordinary regular blob (`100644`) Markdown file — excluding agent instruction files (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`, `.agents/**`, `.claude/**`, `.codex/**`, `.cursor/**`, `.opencode/**`) — `plan` emits `docs_only=true`. Heavy lanes skip and `status` passes in ~20 seconds.
   - **`services` (`selective` PRs)**: Enabled when changed files consist solely of service `.rs` sources/migrations/tests, `.sql` migrations/queries, `web/**` application/test files (excluding `web/package.json` and `web/package-lock.json`), and ordinary `.md` files:
     - **Cargo compile/test closure (`integration`) vs. `runtime_advisory`**: `shadow_plan` computes transitive Cargo `normal` dependencies for `build` and Cargo `normal + dev` dependencies for `integration`. Operational `runtime_consumers` from `.github/ci/inventory.json` are recorded separately under `runtime_advisory` so internal edits to `IAMRusty` do not trigger 11 WireMock-isolated shards of `Hive`, `Telegraph`, and `Manifesto`.
     - **PR build pruning (`K6_PRODUCER_BUILDS`)**: Non-producer service builds (`telegraph`, `hive`, `manifesto`, `work-connect`, `sentinel-sync`) are already compiled by `clippy` and their own `cargo llvm-cov` shards, so `service_scope` prunes them on PRs while preserving all four `/k6-e2e` binary bundle producers (`iam`, `oauth`, `ext-authz`, `monolith`) whenever affected (and even on `full` PRs). `push` on `master` always runs all nine builds.
     - **Web-only PR anchor**: When a PR touches only `web/**` (plus optional `.md` docs), `service_scope` enables `web` smoke and anchors Rust coverage on the lightweight `readiness` unit lane (~1m50s) so `merge-coverage` and `sonar` still evaluate the `AIForAll - New Code 90%` Quality Gate on Web changes without compiling backend test suites.
   - **`full` baseline**: Triggered automatically on `push` to `master`, or on any PR touching `.github/**`, `ops/**`, root `Cargo.toml`/`Cargo.lock`, `.cargo/**`, `rust-toolchain.toml`, `rustycog`, shared workspace crates (`crates/**`, `workers/ext-authz` global configs), or unrecognized paths.
3. **Direct shard matrix emission (`matrices_for_scope`)**:
   `plan` computes the exact JSON shard matrices for all nine coverage services (`iam`: 5 integration shards, `telegraph`: 4, `hive`: 3, `manifesto`: 4, `oauth`: 1, `work-connect`: 1, `sentinel-sync`: 1, `readiness`: 0, `shared`: 1, plus `unit / 0` per service) and passes them directly to `ci-coverage.yml` via `inputs.matrix`. This eliminates nine intermediate `jobs.plan` sub-VMs per run.

### Playwright sharding

Every non-documentation scope runs the browser journeys once across the
`web-e2e` matrix. Each runner owns a single Stateful Contract Twin. The
release-image job keeps the separate Envoy smoke. The [Web coverage contract](../contracts/web-e2e-coverage-and-contract-proof.md#21-producer-sequence)
describes test assignment, complete inventory verification and coverage
merging. When a new case exceeds the 32-test shard budget, add the next
contiguous index to `web-e2e.strategy.matrix.shard` and run the
[local shard commands](../../web/README.md#browser-journeys) with the new total.

The Playwright shards, Web smoke job and k6 host-library step use the hosted
Ubuntu 24.04 runner's [Ubuntu sources](https://ubuntu.com/server/docs/how-to/software/package-management/).
The [step-local APT configuration](../../ops/ci/browser-apt.sh) also applies
to the privileged shell that [Playwright starts for system dependencies](https://playwright.dev/docs/browsers#install-system-dependencies).
It leaves the configured repositories and signature checks intact, excludes
unrelated vendor feeds from these installs and is removed when the step exits.
Keep the two source settings at the top level. APT
[moves binary-specific subtrees into the root](https://github.com/Debian/apt/blob/2.7.14/apt-pkg/contrib/configuration.cc#L646-L697),
including empty parent values that can clear the default `/` directory prefix.

### Weighted LPT sharding and batched `cargo llvm-cov`

- **`lpt_partition` (`ops/ci/pipeline.py`)**: Integration binaries are sorted by descending empirical runtime weight (`TARGET_WEIGHTS`, e.g. `auth_totp`: 160, `auth_password_reset`: 105, `browser_recovery_race`: 55) with deterministic `(package, target)` tie-breaking, and greedily assigned to the lightest shard. On `IAMRusty`, all five shards balance within `252–254` weight units (measured hosted wall-clock: `4m31s` to `6m33s`, down from `14m36s`).
- **Conflict-free `coverage_commands` batching**: When a shard contains targets from multiple crates in the same service group and no two crates define the same `--test <name>`, `coverage_commands` batches all `--package <pkg>` and `--test <target>` flags into a **single `cargo llvm-cov --no-report`** invocation instead of compiling and relinking once per package. If two crates share a target name, the colliding crate is split into a second batch automatically.
- **Background LocalStack pull & `CARGO_BUILD_JOBS=6`**: `ci-coverage.yml` launches `nohup docker pull --quiet localstack/localstack:3.0.2` in the background before `setup-rust` and `apt-get` **only** on SQS-capable services (`iam`, `telegraph`, `hive`, `manifesto`), waiting on the PID right before test execution. All 4-vCPU Linux runners override `.cargo/config.toml`'s 24-thread Windows workstation setting with `CARGO_BUILD_JOBS: "6"`.
- **Isolated Transit fixtures**: the planner marks the LPT shard that owns `iam-service/auth_password_authority` or `hive-service/organization_custody` with `transit: true`. That shard verifies the provider binary and runs the named target separately with `--include-ignored`. The remaining targets retain ordinary batching and their default ignore rules.

> [!IMPORTANT]
> Because `[profile.dev.package]` compiles `argon2` at `opt-level = 3`, password hashing inside integration tests runs at production speed (~14 ms instead of ~380 ms). Tests that issue consecutive probes against rate-limited endpoints — such as `POST /internal/auth/session-liveness/checkpoint`, which enforces `CHECKPOINT_SPACING = 50ms` (`503 SERVICE_UNAVAILABLE` inside 50 ms) — must explicitly pace consecutive probes rather than relying on unoptimized debug Argon2 latency.

---

## 3. How Artifacts Are Produced, Retrieved, and Verified

Every cross-VM handoff in the framework follows the same four-step custody pattern:

1. **Bind at creation**: Producer writes a deterministic JSON receipt (`clippy-receipt.json`, `coverage-receipt.json`, `manifest.json`, `provenance.json`, `selection.json`) containing the exact commit SHA, `GITHUB_RUN_ID`, `GITHUB_RUN_ATTEMPT`, toolchain/policy SHA-256 digests, and payload file hashes.
2. **Verify archive digest before parsing**: When downloading via the GitHub REST API (`reports.py`, `artifacts.py`, `pr_qualification.py`, `image_input.py`) or `actions/download-artifact@v8` (`digest-mismatch: error`), the consumer checks GitHub's `sha256:<hex>` archive digest against the raw zip stream **before** opening the archive.
3. **Enforce strict archive structure**: Custom Python consumers inspect `ZipFile.infolist()` / `tarfile.getmembers()` to reject unexpected filenames, symlinks, special file modes, encrypted entries, path traversal (`..`), or oversized payloads (`MAX_CLIPPY_ZIP`, role bundle limits).
4. **Verify inner provenance against live context**: Extracted receipts are cross-checked against the consumer's expected SHA, policy/toolchain files on disk, and live GitHub Actions job/run metadata. Any mismatch fails closed.

### Family A — Attested PR Base Clippy (`clippy-a<attempt>`)

- **Why**: To block newly introduced Clippy warnings anywhere in the analyzed Rust scope (even on unchanged lines triggered by type/macro edits), PRs compare `HEAD` merge diagnostics against `pull_request.base.sha` (`ops/ci/clippy_regressions.py`). Compiling the entire workspace twice per PR previously cost ~9–10 minutes.
- **Production (`push` on `master`)**:
  `jobs.clippy` runs two JSON passes (`clippy-production.jsonl` forbidding `unwrap_used`/`expect_used`/`panic`, and `clippy-tests.jsonl` allowing them in tests), concatenates `clippy.json`, creates `clippy-receipt.json` via `ops/ci/reports.py clippy-create` (recording `GITHUB_SHA`, `report_sha256`, `.cargo/config.toml` `policy_sha256`, `rust-toolchain.toml` `toolchain_sha256`, and `package_args: ["--workspace"]`), and uploads `clippy-a<attempt>`.
- **Retrieval & verification (`pull_request`)**:
  1. `ops/ci/reports.py clippy-acquire-base --base "$BASE_SHA" --directory .tmp/ci-clippy-base/target/sonar` queries `GET /repos/{repo}/actions/workflows/ci.yml/runs?event=push&branch=master&head_sha={base_sha}`.
  2. It selects non-expired `clippy-a<attempt>` artifacts from matching `master` push runs and downloads the zip via `_SafeArtifactRedirect`, which allows redirects only to `api.github.com`, `*.githubusercontent.com`, or `*.blob.core.windows.net` and strips `Authorization` and `Cookie` headers upon leaving `api.github.com`.
  3. It verifies `"sha256:" + sha256(zip_bytes) == artifact["digest"]`, confirms the zip contains the exact four regular files in `CLIPPY_FILES`, and runs `verify_base_clippy_directory`:
     - `clippy-production.jsonl` and `clippy-tests.jsonl` must each end with a single terminal `{"reason": "build-finished", "success": true}` compiler record, and their concatenation must equal `clippy.json` and `report_sha256`.
     - `policy_sha256` and `toolchain_sha256` must match the PR checkout's `.cargo/config.toml` and `rust-toolchain.toml`, and `package_args` must be `["--workspace"]`.
  4. `clippy_regressions.py` normalizes workspace-absolute `manifest_path` entries (`pr_scope.py:project_path`) into `.tmp/ci-clippy-base` and compares `(path, rule, message, primary_source_text)` warning sets across renames.
  5. **Transparent fallback**: If `base.sha` has no `master` artifact yet (or if the PR edits `.cargo/config.toml` or `rust-toolchain.toml`), `clippy-acquire-base` exits `1` and `ci.yml` compiles `.tmp/ci-clippy-base` locally, sharing object hits with `$GITHUB_WORKSPACE` through `SCCACHE_BASEDIRS`.

### Family B — Coverage Shards (`lcov-<service>-<lane>-<index>-a<attempt>`)

- **Why**: Parallel shards execute on separate VMs, and GitHub's "Re-run failed jobs" can produce artifacts across multiple attempts of the same `run_id`. Naive LCOV wildcard merging would silently admit partial suites, failed tests, or stale attempts.
- **Production (`ci-coverage.yml`)**:
  Each shard runs `ops/ci/pipeline.py run-shard`, executing the batched `cargo llvm-cov` commands, generating `lcov-<service>-<lane>-<index>.info`, and writing a JSON receipt recording `run_id`, `run_attempt`, `GITHUB_SHA`, `scope` (`full` vs `partial`), exact assigned targets, `test_status`, `report_status`, and `lcov_sha256`. Even if `cargo llvm-cov` exits `101` (test assertion failure), LCOV generation still runs so diagnostic coverage can be inspected.
- **Retrieval & verification (`merge-coverage` -> `sonar`)**:
  1. `merge-coverage` queries `gh api /repos/{repo}/actions/runs/{run_id}/jobs?filter=all` to capture the authoritative conclusion of every job in the run, and downloads `lcov-*-*-*-a*` with `digest-mismatch: error`.
  2. `ops/ci/pipeline.py aggregate` reconciles every expected partition in `CI_EXECUTION_SCOPE`:
     - Selects the receipt matching the latest executed attempt of each shard, rejecting missing partitions, foreign `GITHUB_SHA`/`run_id` values, tampered LCOV digests, or failed `report_status`.
     - Always writes `coverage-diagnostic-a<attempt>` (`diagnostic-lcov.info` + `coverage-summary.json`).
     - Emits `authoritative=true` (`lcov-a<attempt>`) **only** when `scope` is `full` and every declared coverage job and test command succeeded (`test_status == 0`).
     - Emits `pr_ready=true` (`pr-selected-coverage-a<attempt>`) on `pull_request` when every selected service partition succeeded.
  3. `sonar` downloads the exact `artifact_id` exported by `merge-coverage` (`digest-mismatch: error`) alongside `clippy`'s `artifact_id` and `web-coverage-admission`'s `artifact_id`. Diagnostic coverage is never passed to SonarCloud.

### Family C — Non-Instrumented k6 Binary & Web Bundles (`k6-binaries-<role>-<run_id>-<attempt>`)

- **Why**: Hosted Kind E2E (`k6-e2e.yml`) tests real multi-service Linux deployments (Envoy mTLS, IAM, OAuthConnect, Ext Authz, Hive, Telegraph, Manifesto, WorkConnect, Sentinel Sync, Web) without invoking Cargo or trusting unverified PR binaries.
- **Production (`build-iam`, `build-oauth`, `build-ext-authz`, `build-monolith`, `web`)**:
  - `.github/actions/build-service` runs `cargo build --locked` (non-instrumented production libs/bins only, never `--all-targets`) and invokes `ops/tests/k6/ci/binaries.py collect` for the four closed roles:
    - `iam` (`build-iam`)
    - `oauth` (`build-oauth`)
    - `ext-authz` (`build-ext-authz`)
    - `recovery` (`build-monolith`: packages `oodhive-monolith`, companion service binaries `hive-service`, `telegraph-service`, `manifesto-service`, `work-connect-service`, `sentinel-sync`, and SQL/migration assets)
  - `binaries.py` rejects forbidden `RUSTFLAGS`, `CARGO_PROFILE_*` overrides, or LLVM coverage instrumentation sections in the resulting ELF binaries, records `aiforall.k6-binaries/v2` metadata (ELF SHA-256, `sccache` wrapper digest, `GITHUB_SHA`), and uploads `k6-binaries-<role>-<run_id>-<attempt>`.
  - `jobs.web` builds `runtime/web/Dockerfile`, runs Envoy smoke tests, extracts `/app/aiforall-web` + `/app/dist/` + `source-revision`, and uploads `k6-binaries-web-<run_id>-<attempt>`.
- **Retrieval, parallel packaging & Kind loading (`artifacts.py`, `pr_qualification.py`, `package.py`, `image_input.py`)**:
  1. **Admission**:
     - On `push` (`master`), `artifacts.py` looks up all five `k6-binaries-*` artifacts from the **current** `(GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_SHA)`.
     - On `/k6-e2e` PR qualification (`pr_qualification.py acquire`), the runner first verifies live collaborator write permission on the repository, resolves the PR's current `(head_sha, base_sha, merge_commit_sha)`, finds the newest successful `CI` run for `head_sha` whose artifacts attest `merge_commit_sha`, checks out `merge_commit_sha` into `.k6-pr-source` with `persist-credentials: false`, and verifies both git parents (`pr_qualification.py verify-tree`) before reading any file from `.k6-pr-source`.
   2. **Verified downloads (`artifacts.py:save_bundles`)**:
      Each runner downloads one archive at a time and verifies its API `sha256:` digest before extraction. Two local workers can extract verified bundles while the next download runs. The runner writes `selection.json` only after all five inputs pass.
  3. **Parallel Docker build, ABI probes & same-VM `--local-daemon` handoff (`package.py`)**:
     `Packager` builds all four role container images (`iam`, `oauth`, `ext-authz`, `recovery`) and runs network-isolated (`--network none`) `ldd -v` ABI resolution probes concurrently across a thread pool (tracking every container/image ID under a lock in `docker-resources.jsonl`). On `k6-e2e.yml`, `package.py --local-daemon` records `"archive_mode": "local_daemon"` and each role's cryptographic `image_id` (`sha256:<64-hex>`) without serializing/hashing/reloading a 1.8 GB `images.tar.gz` tarball on the same VM (`k6-images.yml` retains streaming `gzip -1 -n` `images.tar.gz` archives for cross-run manual imports). `cleanup.py` proves probe container teardown, `image_input.py from_packaging` verifies `docker image inspect` matches every `image_id` and OCI revision label, and `campaign.py` loads all four images in a single `kind load docker-image` batch call.

### Family D — Kind E2E evidence, mechanical budgets and shard merge (`k6-e2e-shard-<shard>-<run_id>-<attempt>`)

- **Why**: Splitting the 18-scenario catalogue across six Kind VMs keeps every shard within `550s` and `225` checks (enforced by `ops/ci/budget_check.py`). Shards skip unused companion deployments and Chromium image builds.
- **Shard partitioning (`campaign.py:SHARD_ASSIGNMENTS` & `shard_cases`)**:
  `jobs.e2e` fans out across six matrix shards (`fail-fast: false`), each provisioning its own isolated Kind cluster, ephemeral CA/PKI, and PostgreSQL 15 logical replication pair:
  - **`transport-oauth`** (`400s` / `70` checks, Chromium, no companions): `iam-health`, all three `auth-envoy-san-*` cases, `auth-oauth-browser`, and `work-connect-browser`.
  - **`browser-account`** (`395s` / `85` checks, HTTP-only, no companions): publishes `auth-browser-signup-setup`, then runs `auth-provider-link-email`, `auth-profile-email-request`, and `auth-profile-email-confirm`.
  - **`browser-protection`** (`420s` / `79` checks, HTTP-only, no companions): creates run-scoped accounts (`publish_case=False`), then runs `auth-browser-totp`, `auth-browser-password-binding` (owns `password_binding` writer checks), and `auth-browser-recovery-cutoff`.
  - **`enterprise-custody`** (`505s` / `163` checks, HTTP-only, companions): creates run-scoped accounts, then runs `auth-browser-logout`, `auth-work-organizations`, and `auth-organization-custody`. The parent checks three custody modes, two command log streams and a physical restore.
  - **`enterprise-ldap`** (`540s` / `217` checks, Chromium, companions): seeds run-scoped accounts, organizations, and directory peers privately (`publish_case=False`), then runs `auth-work-ldap` alone.
  - **`enterprise-ad`** (`540s` / `76` checks, Chromium, companions): runs `auth-work-ad-contract` with Samba AD over LDAPS, an independent OpenLDAP control, Kerberos-backed Dex and password fallback after removal of the test ticket. Microsoft interoperability remains unverified.
- **Mechanical CI shard-budget gate (`ops/ci/budget_check.py`)**:
  Runs offline in `ci.yml` (`plan` with `--rust-only` on every non-docs PR, and full gate in `infra-static`), `k6-e2e.yml`, `ops/tests/test_ci_budget.py`, and `.githooks/pre-commit`. Fails hard if any new k6 scenario is unassigned, any k6 shard exceeds `550s` or `225` checks, any single k6 case exceeds `540s` or `220` checks, `k6-e2e.yml` drifts from `campaign.SHARDS` or drops `--local-daemon`, any Rust coverage shard exceeds `320` LPT weight or `18` targets, or `ci.yml`/`ci-coverage.yml` regress DAG or `CARGO_BUILD_JOBS` invariants.
- **Per-shard upload**:
  After `campaign.py clean` (`if: always()`), each shard uploads only the 12 allowlisted sanitized files under `campaign/public/` as `k6-e2e-shard-<shard>-<run_id>-<attempt>` (never private logs, kubeconfigs, TLS keys, cookies, or OAuth URLs), plus `k6-packaging-evidence-<shard>-<run_id>-<attempt>`.
- **Non-mutating merge & projection (`jobs.report` -> `reporting.py merge-shards` & `project`)**:
  1. `jobs.report` (read-only permissions; verifies `.k6-pr-source` with `verify-tree` on PR runs) downloads `k6-e2e-shard-*-<run_id>-<attempt>` with `digest-mismatch: error`.
  2. `reporting.py merge-shards` locates all configured shards (`SHARDS`) and verifies:
     - Every shard is present exactly once and has a distinct 32-hex `run_id` and matching `selection.json`.
     - All shards attest identical harness, target, SDK, packaging revision, tools, producer run and attempt, five binary bundle identities and packaging input hashes. Each runner verifies its own image IDs before use. `shard_images` preserves those different local outputs in the merged provenance.
     - All shards passed `cleanup.json` (`status == "PASS"`, `owned_running == 0`, `errors == []`), `transport-oauth` recorded `restoration == "PASS"`, and every catalogue `cases/<case>.json` file is present on disk.
  3. **Crucial integrity invariant — zero raw receipt mutation**:
      Each k6 summary (`cases/<case>.json`) and Chromium witness embeds the random 128-bit `run_id` generated by its own Kind shard VM. `merge_shards` preserves each case receipt, combines the browser witnesses without changing their identities, and records a `case_run_ids: {case: shard_run_id}` map in the merged `report.json`. `reporting.py project` validates each summary (`evidence.accept_summary`) and each Chromium sandbox witness (`browser_passed` for OAuth, WorkConnect, LDAP and the AD contract) against `case_run_ids[case]`.
  4. `jobs.report` uploads the unified `k6-e2e-<run_id>-<attempt>` artifact and generates Allure 2.46.2 HTML, `status.json` and `badge.json` in `k6-e2e-report-<run_id>-<attempt>`. It retains diagnostics before enforcing both the matrix result and `steps.report.outputs.e2e_status == 'passed'`. A failed or incomplete projection prevents PR qualification.

---

## 4. Measured Benchmarks and Local Verification

### Hosted benchmark (PR #157, run `50611464888`, warm `sccache`)

- **Full 46-job monorepo CI + SonarCloud Quality Gate** (capped by GitHub's 20-VM personal concurrency limit): **17m28s** (`1048s`), down from **~28m** (-38%).
- **IAMRusty integration shards (5 LPT shards)**: **4m31s, 5m35s, 5m51s, 6m12s, 6m33s** (`unit`: **2m52s**), down from **14m36s** on the bottleneck shard (-55%).
- **Manifesto integration shards (4 LPT shards)**: **3m53s, 3m58s, 4m36s, 4m49s** (`unit`: **2m46s**), down from **11m+**.
- **Telegraph integration shards (4 LPT shards)**: **3m42s, 4m09s, 4m28s, 4m40s** (`unit`: **2m20s**).
- **Hive integration shards (3 LPT shards)**: **2m47s, 3m25s, 3m40s** (`unit`: **2m18s**).
- **Clippy full workspace**: **7m10s** (`clippy-acquire-base` reused `master`'s attested `clippy-a1` artifact in < 2 seconds without recompiling `base.sha`).
- **Coverage merge & SonarCloud**: `Merge coverage` **42s**, `SonarCloud` **1m42s**, `CI scope and result` **7s**.

### Local contract test suites (no Docker, Kind, or cluster required)

Run these offline suites whenever modifying `.github/workflows/*.yml`, `ops/ci/*.py`, or `ops/tests/k6/ci/*.py`:

```bash
# CI planner, LPT sharding, selective PR scope, Clippy base artifact verification, and static YAML checks
PYTHONPATH=ops/ci:ops/tests python3 -B -m unittest discover -s ops/tests -p "test_ci_pipeline.py" -v
PYTHONPATH=ops/ci:ops/tests python3 -B -m unittest discover -s ops/tests -p "test_pr_scope.py" -v
PYTHONPATH=ops/ci:ops/tests python3 -B -m unittest discover -s ops/tests -p "test_infra_static.py" -v
PYTHONPATH=ops/ci:ops/tests python3 -B -m unittest discover -s ops/tests -p "test_clippy*.py" -v

# k6 bundle custody, parallel packaging, shard partitioning, non-mutating merge, and PR admission
python3 -B -m unittest discover -s ops/tests/k6/tests -p "test_*.py"
node --test ops/tests/k6/tests/*.test.cjs ops/tests/k6/tests/*.test.mjs
```
