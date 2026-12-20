# CI compiler caching and service-local test lanes

Implementation status: published under [ADR-0507](../adr/0507-ci-service-local-dag-shared-compiler-cache.md), with DAG flattening, weighted LPT sharding, selective PR closures, attested base Clippy artifact reuse, and 3-shard Kind E2E orchestration documented in detail in [CI Test Orchestration Framework and Attested Artifact Pipeline](ci-test-framework-and-artifacts.md). Two earlier full hosted executions met the user's criterion excluding Telegraph integration tests, but their GitHub conclusions remained red and did not qualify Sonar. See [those historical results](../missions/20261118-ci-cache-hosted-qualification.md). A subsequent [diagnostic run](../missions/20261118-sccache-backend-errors.md) qualified canonical coverage and Sonar with all Telegraph partitions successful; its overall workflow remained red because of an unrelated report deployment failure. Cache throttling and reservation conflicts remain unresolved.

The published [coverage-outcome and Telegraph partition amendment](../missions/20261118-ci-coverage-outcomes-and-telegraph-shards.md) has hosted proof: real diagnostic merging succeeds despite failed Telegraph tests. The earlier two-run results apply to their recorded source/layout. Finer partitioning is deployed but did not eliminate Telegraph intermittency on the observed run.

## What is shared

Every existing Rust build/test/lint lane installs the same pinned sccache release. The repository installer verifies the archive before parsing/extraction, exposes only the verified executable and registers no upstream executable post hook. Its GHA backend stores independently keyed compilation results, not one mutable archive that concurrent jobs must merge.

Keys distinguish sources, dependencies, compiler arguments, toolchain, target and features. Different coverage/feature variants remain different results. Local crates can be eligible for caching; linker-producing crates and metadata-only checks are not equivalent to cacheable libraries.

One registry-only Cargo download archive is shared by all lanes. Only the trusted push/master `build-iam` job saves it. It contains no `target/` or Cargo-bin archive. A cache miss remains a real build; installation/digest and compiler failures remain failures.

The credential bridge also exports `ACTIONS_CACHE_SERVICE_V2=true` for this github.com repository. With the pinned OpenDAL0.58.1 backend, `ACTIONS_RESULTS_URL` and the runtime token alone do not select the v2 protocol: an absent service flag selects retired v1 calls against the results endpoint and produces404/write failures. `SCCACHE_GHA_VERSION` remains the cache namespace, not the service-protocol selector. See [the pinned backend selection](https://github.com/apache/opendal/blob/v0.58.1/core/services/ghac/src/core.rs#L432-L459).

Do not clear caches between runs. Do not expect a cache hit for every invocation or claim less than 10 GB without measuring the hosted working set. Explicit local statistics steps authenticate the executable before invoking it. Missing runner cache capabilities disable remote caching instead of qualifying or failing the compiler result.

### Backend error diagnostics

The IAM build captures daemon diagnostics for sccache 0.19.0 using only server debug and compiler error logging. The raw log stays in the hosted runner's temporary directory and is never printed or uploaded: backend errors can include scoped credentials or signed URLs.

`ops/ci/cache_diagnostics.py` publishes only fixed classification labels and numeric counts in `iam-cache-diagnostics` (three-day retention). It distinguishes remote lookup and asynchronous write failures, OpenDAL error kinds, HTTP status codes and selected transport signals. Unknown failures remain counted; no arbitrary error text is echoed. Tests cover secret non-disclosure and artifact wiring.

In this sccache version, remote lookup failures can increment **Cache errors** even when the separately displayed **Cache read errors** counter is zero. Treat the counters as implementation-specific signals, not disjoint failed-compilation totals. Diagnostic capture changes no cache namespace, quota, build selection or test verdict.

The [hosted backend investigation](../missions/20261118-sccache-backend-errors.md) reproduced HTTP 429 throttling on lookups and writes, plus HTTP 409 duplicate entry reservations. Cache reuse works, but clean backend operation remains unqualified; no traffic-control or retry-policy fix has been applied.

The workflow neither raises the repository quota nor configures billing. Existing `v0-rust-<service>-...` target archives are no longer refreshed by the new workflow. No remote caches were deleted during the initial local implementation. The user subsequently authorized an explicit repository-wide Actions cache reset before hosted qualification on 2026-11-18.

## Build and test dependencies

Named native build jobs, coverage matrices, `clippy`, `ext-authz-unit`, `apparatus-p0`, and `web` start directly after `plan`, without waiting on `fmt` or on `build-*` jobs. Root `plan` emits the exact coverage shard matrices (`plan.outputs.matrices`) directly into `ci-coverage.yml`, eliminating intermediate per-service `jobs.plan` sub-VMs. Hosted E2E waits only for the four binary producers (`build-iam`, `build-oauth`, `build-ext-authz`, `build-monolith`) and `web`. On pull requests (including `full`-scope PRs), the five redundant non-bundle builds (`telegraph`, `hive`, `manifesto`, `work-connect`, `sentinel-sync`) are skipped because `clippy` and `cargo llvm-cov` already compile those targets; `push` on `master` runs all nine builds.

Native builds compile production libraries/binaries using `cargo build --locked` with the unchanged package lists. They do not compile integration test targets before coverage jobs compile them. All 4-vCPU Linux GitHub runners set `CARGO_BUILD_JOBS=6` (overriding workstation `.cargo/config.toml` `jobs = 24`), and `[profile.dev.package]` in `Cargo.toml` compiles pure-Rust cryptographic dependencies (`argon2`, `rsa`, `num-bigint-dig`, `num-bigint`, `crypto-bigint`, `pbkdf2`, `scrypt` at `opt-level = 3`; `sha2`, `p256`, `ed25519-dalek` at `opt-level = 2`) so password hashing and signatures execute at production speed inside debug/coverage tests.

The manual `IAM warm-cache qualification` workflow builds IAM, flushes compiler-cache writes, then rebuilds IAM on a fresh runner. It transfers no target artifacts and publishes separate Cargo timings; complete job timelines include setup/cache overhead. The first job may read existing caches and is not a forced cold-cache baseline. Reserved branch `ci-iam-cache-qualification` also triggers this focused workflow without the full master CI. The [first measured pair](../missions/20261118-ci-warm-build-time.md#hosted-qualification-result) reduced Cargo time from 82 to 48 seconds, while slower system dependency setup made the second job longer overall.

Whole integration targets are deterministically partitioned using weighted Longest-Processing-Time (`lpt_partition` in `ops/ci/pipeline.py` with empirical `TARGET_WEIGHTS`): IAM 5, Telegraph 4, Hive 3, Manifesto 4, plus 1 integration shard each for OAuthConnect, WorkConnect, Sentinel Sync, and Shared Apparatus contracts. Within each shard, conflict-free `--package` and `--test` arguments are batched into a single `cargo llvm-cov` invocation rather than relinking once per package, and `localstack/localstack:3.0.2` is pulled asynchronously in the background only for the four SQS-capable services (`iam`, `telegraph`, `hive`, `manifesto`). Each partition keeps normal Cargo/libtest execution; it does not spawn process-per-test runners or remove `#[serial]` fixture protections. Unit lib/bin targets run once in their own `unit / 0` lane.

The explicit baseline inventory is `.github/ci/inventory.json`. "Full" means its declared coverage scope, not a claim that every workspace package is covered. The existing coverage gaps and opt-in live-test boundaries are recorded there.

### Register a package or service

`ops/ci/pipeline.py` assigns manifest paths to service groups using `GROUPS`.
The number next to a path is its integration partition count. The planner
compares Cargo metadata to `packages` in `.github/ci/inventory.json`. Every
workspace package must have one matching owner. A missing, stale or misplaced
entry fails `plan` before selective execution. The required `CI scope and
result` check rejects an unsuccessful plan. The
[pre-commit hook](../CARGO_FMT_PRE_COMMIT.md) checks staged inputs locally.

- `packages` lists all crates, including application libraries.
- `builds` names production Cargo roots. Their dependencies are built transitively.
- `coverage` lists packages whose unit and integration targets the runner
  partitions. Both Connect services have a unit lane and one integration
  partition. The shared lane also runs `idp-connect-contract` with its
  `server` feature. Without that feature the `v2_contract` target can
  succeed with zero tests. Keep the feature in both the planner and the
  coverage receipts. Register corresponding jobs in `BUILD_JOBS`, `INTEGRATION_JOBS`
  and the workflow, including coverage aggregation and the final check.
- `runtime_consumers` adds operational dependents that Cargo alone cannot
  infer. For example, WorkConnect serves OAuthConnect and can be embedded in
  the monolith. This does not register a browser E2E scenario.

Run the inventory command and `ops/tests/test_ci_pipeline.py`,
`ops/tests/test_pr_scope.py` and `ops/tests/test_staged_inventory.py` when
changing registration. The inventory validates membership, not whether a
test has run or whether a coverage percentage meets a threshold.

## Evidence, not best-effort coverage

Each shard publishes LCOV and a receipt binding source/run/attempt, policy/toolchain, scope, assigned targets, result and report digest. Aggregation rejects missing, duplicate, partial, foreign or corrupted evidence and failed report generation. A failed test command alone no longer prevents valid report data from merging.

Every successful merge publishes `coverage-diagnostic-a<attempt>`: `diagnostic-lcov.info` plus `coverage-summary.json`, with partition outcomes, producer attempts, and qualification reasons. When a coverage job fails, this artifact remains diagnostic and execution completeness is unproven. Individual shard reports remain available even if the overall run is red. If a shard fails before generating coverage, its report cannot be recovered; that shard must run again.

Only full-scope, complete evidence with successful coverage jobs and test/report outcomes emits canonical `lcov-a<attempt>`. For a selected PR scope, Sonar instead requires the qualified PR coverage artifact described below. Sonar verifies the admitted artifact and never uses diagnostic or empty coverage as a fallback. Clippy runs its independent policies, and Sonar imports without Cargo.

For example, `test_status=101` with `report_status=0` now allows diagnostic merging instead of triggering the old generic rejection. This does not assert that exit101 was an assertion-only failure, nor does it qualify authoritative coverage. Identity, partition, report-generation and digest failures remain blocking and receive explicit diagnostics.

`CI scope and result` fails on selected jobs that fail, are cancelled or are unexpectedly skipped. Diagnostic coverage is not a passing Sonar result.

## PR execution scope

`master` runs the complete baseline. On pull requests, `ops/ci/pr_scope.py` verifies the exact two-parent GitHub merge tree against its effective first parent and selects one of three scopes:

- **Markdown-only (`docs-only`)**: A non-empty PR diff containing only regular (`100644`) `.md` files — excluding agent instruction files (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`, and `.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.opencode/` trees) — runs only `plan` and `CI scope and result` without scheduling builds, tests, Clippy, coverage, or Sonar.
- **Selective service/Web scope (`services`)**: Admitted when changed paths contain only recognized service `.rs` files (`src/`, `migrations/`, `tests/`), `.sql` migrations/queries (`src/`, `migrations/`), `web/**` application/test files (excluding `web/package.json` and `web/package-lock.json`), and ordinary `.md` docs. Cargo production dependencies expand affected k6 producer builds (`K6_PRODUCER_BUILDS`), while Cargo compile + dev-dependencies expand `integration` suites. Operational `runtime_consumers` are recorded separately under `runtime_advisory` rather than forcing WireMock-isolated downstream suites to recompile. `web/**`-only PRs enable `web` smoke and anchor Rust coverage on the lightweight `readiness` unit lane so `merge-coverage` and `sonar` still evaluate Web Quality Gates.
- **Full baseline (`full`)**: Selected on `master` pushes, when `CI_SELECTIVE_PR_TESTS=false`, or whenever a PR touches workflows, `ops/`, manifests/lockfiles, toolchain/Cargo configs, `rustycog`, shared workspace crates, agent instruction files, or unrecognized paths.

PRs produce LCOV and Clippy reports for the tested merge. Selected scopes lint the selected service packages with the existing two-pass policy. The PR quality summary records changed Rust lines found in LCOV and reports unmapped lines separately; they are not counted as covered or assumed to be executable. Use **Re-run failed jobs** to retry unsuccessful coverage jobs. Aggregation requires the latest execution of every selected partition for the same run and tested SHA. A previously successful partition can be reused if its job was not rerun and its report is still available. Selected coverage may qualify PR new-code analysis, never canonical monorepo coverage. The `pr-quality-a<attempt>` artifact records the evidence for that analysis. Sonar PR analysis imports only Clippy warnings whose primary location overlaps the diff. The scanner runs on the PR head only if its tree matches the tested merge, the PR can access scanner credentials, and a scoped LCOV report has file records for the changed non-test Rust sources.

The automatic hosted k6 campaign still requires its binary producers to run in
the same attempt. If that campaign needs to be rerun and the producers would
otherwise be skipped, rerun all CI jobs.

The Clippy job also checks for regressions before Sonar. On PRs it first attempts to acquire the immutable `clippy-a<attempt>` artifact already published by `push/master` for `pull_request.base.sha` via `ops/ci/reports.py clippy-acquire-base`, verifying the GitHub API `sha256:` zip digest before extraction, the four-file archive allowlist, `clippy-receipt.json` (`GITHUB_SHA`, `report_sha256`, `.cargo/config.toml` `policy_sha256`, `rust-toolchain.toml` `toolchain_sha256`, and `--workspace` scope), and terminal `build-finished` records. When no matching `master` artifact exists or policy/toolchain hashes changed, it falls back transparently to compiling `.tmp/ci-clippy-base` locally with `SCCACHE_BASEDIRS` path normalization across `.tmp/ci-clippy-base` and `$GITHUB_WORKSPACE`. `ops/ci/clippy_regressions.py` rejects new warnings in tracked Rust files, including on unchanged lines, matching existing warnings by rule, message, and primary source text. Sonar's line-based PR quality gate remains independent, and branch builds still lint only their own revision.

For non-documentation PRs, a skipped or unsuccessful Sonar scan blocks the required GitHub check. The scanner waits for the verdict of the project's `AIForAll - New Code 90%` gate: at least 90% coverage of coverable new code and zero new code smells, in addition to the original Sonar way conditions. The project disables Sonar's coverage and duplication exception for small changes. `master` still submits full, unfiltered reports without making its CI wait for a Sonar gate verdict.

Do not expose scanner credentials to forks or Dependabot. After reviewing a
Dependabot PR from this repository, a maintainer can push its branch with
the current `master` merged in. The new PR run uses the maintainer's Actions
context and can scan that PR, provided the tested merge and the PR head
have the same tree. Rerunning the bot's original run preserves its
[restricted credentials](https://docs.github.com/en/code-security/reference/supply-chain-security/troubleshoot-dependabot/dependabot-on-actions#manually-re-running-a-workflow).
Fork PRs still need a reviewed same-repository branch for a Sonar verdict.

## Native bundle migration and publication

Native E2E bundles use `aiforall.k6-binaries/v2`. The actual sccache wrapper, version and executable digest are retained and validated, not cleared during collection. Role/job bindings are closed:

- `iam`: `build-iam`, `Build (IAMRusty)`.
- `oauth`: `build-oauth`, `Build (OAuthConnect)`.
- `ext-authz`: `build-ext-authz`, `Build (Ext Authz)`.

The new native reader rejects v1 bundles. Already saved image admission is unchanged. The user authorized publication of the announced migration on 2026-11-18; external required-check configuration remains unchanged. Selective PR activation requires separate approval.

## Qualification still required

Local Python refusal/planner tests and actionlint validate wiring and deterministic contracts. They do not prove hosted cold/warm performance, GHA rate-limit behavior, real Linux fixture health, coverage equivalence or backend-unavailable behavior.

Hosted persistent cache write/read and compiler fallback have now been observed, including reuse on a second full execution. Full coverage equivalence, successful Sonar import, unavailable-backend qualification and the cause of remaining write errors are still open. Do not infer steady-state storage/time gains from the current snapshots. No local Docker, Kind or WSL startup is needed for the static checks.
