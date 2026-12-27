# oodhive agent workflows

[`AGENTS.md`](../../AGENTS.md) is the startup checklist. Read the relevant
section of this guide before acting in its scope.

## MCP and context

- Load `aiforall-mcp-workflow` for the routing and fallback procedure. If the
  skill is not exposed, read its [source](../../.agents/skills/aiforall-mcp-workflow/SKILL.md)
  and report the fallback. Load `serena` before symbolic edits; check the
  active root and revision, and inspect callers and implementations before
  changing a cross-file contract. Prefer symbolic edits when coverage and
  permissions allow; use targeted patches for small changes, configuration,
  docs, generated files, or worktrees the shared index cannot see.
- Start Rust behavior, reuse, debugging and impact questions with Rust Code
  MCP. With no entry point, use hybrid `search` (`local-qwen3-4b`), then
  inspect the best 3–5 candidates. With a known symbol, start from the
  relevant HIR edge: `who_calls` upstream, `calls_from` downstream,
  `who_uses` for consumers or `who_imports` for imports. Follow only the
  paths needed for the decision. Verify the behavior in the source.
- Go directly to Serena for a local symbol body, implementation lookup,
  edit or diagnostic. Check test and fixture coverage independently;
  integrations, macros and dynamic dispatch may be missing from HIR.
  A literal search is appropriate for exact text, not a substitute for
  analyzing a shared contract.
- For Web TypeScript use the [graph setup](ttsc-graph-mcp.md);
  verify the checkout and `web/tsconfig.json`. Use Serena or targeted file
  reads for bodies and edits; use targeted worktree files when the graph
  covers only the canonical checkout. Never use `activate_project` on shared
  Serena.
- After a batch of canonical Rust, `Cargo.toml`, or `Cargo.lock` edits, call
  `build_hypergraph` with `force_rebuild: false` before graph use or handoff.
  Before hybrid search of changed code, refresh separately with
  `index_codebase`, `embedding_profile: "local-qwen3-4b"` and
  `force_reindex: false`. Do not overlap refreshes or count failed ones as
  fresh. A refresh cannot add an excluded worktree to the canonical graph.
- Check scope, pagination, exclusions, freshness, features, macros, and tests
  before drawing conclusions from an empty result. Correct malformed calls
  or retry a genuine failure once when justified. If Rust MCP is down, use
  Serena and targeted files; if Serena is down, use HIR and targeted files;
  if both are down, use bounded file tools and defer cross-file changes
  whose invariants cannot be verified. Report location, impact, and verified
  limits; no index count proves the absence of a caller or test.
- Use Context Mode `ctx_execute` with `file` and `CTX_FILE` for large file
  analysis, and `ctx_batch` for independent commands. On 1.x clients, use
  `ctx_execute_file` / `ctx_batch_execute`; discover the actual schemas.
  Filter long results before returning them. Keep independent successes if
  another call fails, inspect fulfilled results for errors, await in-flight
  calls, and do not duplicate them. Reuse relevant evidence at the same
  revision. For a real Context Mode outage, request consent before proceeding
  with a bounded fallback; a script error is not an outage.
- Use `aiforall-context-functions` for recurring or nontrivial post-processing
  when its validated functions apply. Keep candidate writes under its
  `candidates/` directory and within authorized scope. Read-only work may
  propose a candidate. No automatic import, promotion, or global library.
  Use `aiforall-context-ingest` only on request, inspect the actual scripts and
  results first, and default to inspect. No automatic post-mission ingestion.
- Shared 1MCP is on port `3062` with canonical root
  `C:/Users/djden/source/repos/AIForAll`; `.tmp` and `.worktrees` are excluded.
  Project policy denies GrepAI MCP and its skills. Do not restart its watcher or alter its PID/index as
  a fallback. Preserve Qwen3-Embedding-4B Candle/CUDA/2560 residency; do not
  clear runtime/cache, alter the shared backend, or fall back to 8B, CPU, or a
  paid service. Manual VRAM control: `aiforall-mcp-vram free|warm|status`.
  An active request may delay `free`; the next use or `warm` reloads the
  backend. Do not add a daemon. See the
  [installation and rollback record](../rust-code-mcp.md).

## OpenCode routing

| Primary profile | When to use it |
| --- | --- |
| `build` | Handle routine tasks directly. For authorized delegation, select the profile that owns the open decision or proof. The `browse`, Kubernetes MCP, and Inspektor Gadget tools are hidden from this profile. |
| `build-web` | Use when the task needs the real browser, including rendered UI review. Load `browser` before using the in-app browser and follow the separately documented rules for `browse`. |
| `build-infra` | Use when an authorized diagnosis needs Kubernetes or Inspektor Gadget. Load `kubernetes-health` for read-only diagnosis and follow the runtime gates below. |

These permissions are part of the project configuration. They do not change
global MCP connections or authorize runtime operations. The browser built into
the app is separate from the `browse` MCP. OpenCode also documents
`mcp.servers.<name>.disabled` as a whole-project server setting; this repository
sets it for `grepai`. Profile rules leave a capability available to the matching
workflow. Keep Code Mode enabled and bound even routine Git inventories and
tool output.

Project profiles have edit access. Assignment scope still determines which
files a profile should edit: architects can write proposed design records,
test engineers edit the required tests and fixtures, and independent
reviewers report findings for the author to fix.

Project profiles do not pin a model. For native subagents, omit `model` so
[OpenCode inherits the parent session's model](https://opencode.ai/docs/agents/#model).
Pass an explicit override only when requested by the user. Independent Build
sessions have no parent; the [delivery coordinator](../../.agents/skills/aiforall-parallel-delivery/runbook.md#independent-build-sessions)
passes the active selection explicitly.

When delegating Rust exploration or review, pass the question, revision,
known evidence and relevant test boundary. Ask for the dependency or
behavior that informed the recommendation and any coverage limits.
Reviewers start with the diff and apply Rust Code MCP when tracing beyond
it. A local finding needs no unrelated search. The `explore` profile can
query the prepared index; the primary session owns any required refresh.

The primary `build` session also owns delivery refinement and prioritization.
OpenCode discovers repository skills under `.agents/skills/`. The general
review skills (`review`, `review-*`) are advertised only to reviewer
profiles, including the design reviewer. These agent permissions govern
the model's skill tool; a caller who explicitly attaches a skill through
the session API is a separate path. Follow each skill's own delegation and
authorization rules when using it.

## Rust architecture check

Run from the checkout:

```sh
cargo run --quiet --locked --manifest-path ops/architecture-check/Cargo.toml
```

The checker reads Cargo manifests, Rust syntax, test configuration and selected
deployment and authorization files. It reports the file and what to fix. CI
runs it against the entire checkout. The OpenCode project plugin appends the
same findings to successful edits to covered inputs; CI also sees changes
made through shell commands, other tools, and merges.

- `ARCH001`: Keep transport/persistence dependencies out of the domain, keep
  application dependencies directed inward, and use published contracts across
  service boundaries. Checks include workspace inheritance, renamed packages,
  and target-specific dependencies. Test-only Cargo dependencies are excluded.
- `ARCH002`: Declare and implement framework commands and command handlers in
  `application/src/command` (`command.rs` or descendants).
- `ARCH003`: Declare and implement concrete adapters for known repository ports
  in `infra/src/repository`. Generic blanket implementations and test doubles
  under test-only configuration are excluded.
- `ARCH004`: Declare repository ports in `domain/src/port/repository`. In addition
  to traits in the repository module, the checker recognizes public
  `*Repository` traits in domain and application crates. The existing IAMRusty
  `ProfileEmailVerificationRepository` use-case port is a path-specific
  exception; its concrete adapter is still checked.
- `ARCH005`: Use `RUN_ENV`, not `RUST_ENVIRONMENT`, in Compose and deployment
  YAML. The static check recognizes ordinary list, mapping and inline `name`
  declarations; it does not render templates or resolve environment values.
- `ARCH006`: Keep the default HTTP integration queues disabled for Hive,
  IAMRusty and Manifesto. Hive and Manifesto opt in only in their dedicated SQS
  routing tests with the service's own environment prefix; IAMRusty uses the
  typed override in its browser TLS fixture. Telegraph's consumer fixture retains SQS.
  Verify the default descriptors use a real database and the expected OpenFGA
  fixture, and disable caching in profiles using that fixture (ADRs 0200–0202).
- `ARCH007`: Check literal HTTP guard object types and supported permission
  relations against `ops/openfga/model.fga`. For named parameters on the same
  fluent route chain, check that the route declares the parameter. This does
  not evaluate permission decisions or compare DSL and JSON semantics.
- `ARCH008`: Declare and register each convention-named migration file once,
  with unique identifiers in ascending order in `MigratorTrait::migrations`.
  This does not execute migrations or prove data compatibility.
- `ARCH009`: Bind HTTP/TLS listeners in production services, runtimes, and
  workers via `security_invariants::{serve_hardened_router,start_hardened_router_owned}`
  (never raw `rustycog::http::{serve_router,start_router_owned}`).
- `ARCH010`: Forbid duplicate `is_hardened_runtime` definitions and fail-open
  `.is_ok_and(...)` wrappers around `is_hardened_runtime`; use
  `security_invariants::is_hardened_process_env()`.
- `ARCH011`: Keep every security artifact under `ops/deploy/security`,
  `ops/deploy/openbao`, Kyverno policies, and `deny.toml` wired into active
  manifests or CI workflows (no orphan security artifacts).
- `ARCH012`: Enforce explicit `RUN_ENV` via `require_run_env` in every
  production service, runtime, or worker binary entrypoint.
- `ARCH013`: Require an explicit authentication posture (`.authenticated()`,
  `.might_be_authenticated()`, mTLS peer guard, or a self-pruning entry in
  `AUDITED_PUBLIC_ROUTES`) on every `RouteBuilder` route.
- `ARCH014`: Require `.authenticated()` and a non-`Read` permission
  (`Write`, `Admin`, or `Owner`, or a self-pruning entry in
  `AUDITED_COMMAND_AUTHZ_MUTATIONS`) on every mutating tenant `RouteBuilder`
  route (`{organization_id}` / `{project_id}`).
- `ARCH015`: Forbid session-level or unaudited raw `app.current_*` GUC writes
  outside `crates/tenant-vault/`, require `enforce_process_postgres_role` in
  Hive/Manifesto/Telegraph `setup/src/app.rs`, and require scoped RLS helpers
  in repositories touching RLS-guarded entities.
- `ARCH016`: Enforce local YAML security invariants under `ops/deploy/` (no
  `hostPort`, `privileged: true`, `hostNetwork`/`hostPID`/`hostIPC: true`,
  `:latest` tags, or `.pem`/`.key` in `configMapGenerator`, with self-pruning
  audited exceptions for Kind node config and Calico CNI).
- `ARCH017`: Enforce GitHub Actions supply-chain invariants in
  `.github/workflows/` (explicit top-level `permissions:`, no
  `pull_request_target`, and 40-hex commit SHA pinning on all external `uses:`).

When a security rule (`ARCH009`–`ARCH017`) blocks a task or requires an
exception or refinement, load `aiforall-security-rules` before editing the
checker. Never thrash around an impossible rule and never weaken a rule
without explicit proof and approval.

The checker follows module files, ordinary imports, aliases and re-exports. It
does not expand macros, resolve arbitrary Rust types or `cfg` combinations,
inspect transitive dependencies, or judge which service owns a new behavior.
Unrecognized or ambiguous roles can still require review. The checker has an
independent lockfile; it does not compile the application's services.

## Context continuity

Keep stable invariants in `AGENTS.md` and subject-specific instructions in
skills or source documents. Use bounded tool output during ordinary work.
Before a long phase boundary or a new session, persist the exact revision,
decisions, validation results, blockers, next action, and paths to the
applicable sources in the existing handoff or evidence record.

OpenCode [summary compaction](https://opencode.ai/docs/compaction) keeps a
checkpoint and a recent conversation window. The full body of an older
skill invocation can leave the active context; the summary may keep only
its relevant conclusions. Reload the skill by ID if its exact procedure is
needed again. Preserve decisions and references rather than copying the
skill body into the handoff. A fresh session at a phase boundary can resume
from the same record without inheriting the full conversation.

## Local runtime and infrastructure

- Before preflight or evidence capture load `aiforall-test-evidence` for
  Apparatus/IT/E2E and `aiforall-k6` for k6. Before starting or ending the
  runtime load `local-runtime-lifecycle` and follow
  [the lifecycle rule](../../.cursor/rules/local-runtime-lifecycle.mdc).
  Inspect transitive harness deletions and replacements. Document replaced
  Pod/AdmissionRecord UIDs in the permitted local m6 cycle; a matching name
  or digest does not establish ownership.
- Cargo is native Windows, with `[build] jobs = 24`; no conflicting job
  overrides. Use `I:\cargo-target\AIForAll` by default, and never share it
  with Linux. Docker builds Linux artifacts for Kind; Kind does not compile.
  For integration tests the Windows executable uses third-party
  testcontainers fixtures. Do not build or run the application in Docker
  for those tests, or substitute Kind or Compose.
- Default manual/E2E target: `kind-aiforall-local`. Use
  `kind-aiforall-local-full` only with explicit authorization for the
  full-profile scenario. Start no Kind E2E until corrections and final IT
  are complete. Do not wake runtimes for docs or static work. Follow
  [infrastructure safety](../../.cursor/rules/infra-safety.mdc):
  never target production, `kind-apparatus-p4-it`, `rancher-desktop`, or
  unlisted contexts.
- Maintain a non-secret ledger and shared lease before long operations.
  Inventory Docker IDs before creation and register owned resources using
  [the Docker registry rule](../../.cursor/rules/docker-resource-registry.mdc).
  Before handoff or on failure, gracefully stop unneeded owned resources,
  announce the scope and volatile state loss, and verify no leaks. At the end
  of an IT batch stop owned testcontainers by full ID and remove verified
  owned `Exited(0)` fixtures, with a before/after inventory. Never prune,
  identify ownership by name, or touch another lease. After the campaign,
  stop Docker Desktop and run `wsl --shutdown` only if no other workload,
  unknown ownership, or protected cluster would be affected; otherwise
  report remaining usage and ask. Verify shutdown without the Docker CLI.
  Do not interrupt Git or a background publisher. A disconnect is not cleanup.
- Use `envoy-runtime-debug` for routing/TLS and find the failing hop before
  changing configuration. Use Inspektor Gadget only if already deployed and
  Ready; otherwise kernel/TCP/DNS evidence that needs it is `INCONCLUSIVE`.
  After significant infrastructure changes, separately verify the runtime
  and network path read-only and report `PASS`, `FAIL`, or `INCONCLUSIVE`.
- Standing credential approval is limited to known oodhive local test
  fixtures at known local, authorized destinations. Unknown provenance,
  production, personal, other projects, and shared/hosted credentials are
  out of scope. Pass values directly to tools; never print them or commit
  them. Credential approval does not grant runtime or destructive access.

## Local preflight before PR push

- Run `python -B ops/ci/preflight.py` before opening or updating a PR and before
  requesting `/k6-e2e`. Add `--coverage` whenever production Rust code changed so
  changed-line coverage (`>= 90%`) is verified locally via `cargo llvm-cov` before
  uploading to SonarCloud.
- `ops/ci/preflight.py` runs four progressive stages derived from `git diff origin/master...HEAD`:
  1. **Static & Sonar-parity (`--mode fast`)**: edition-aware `rustfmt` check on
     changed `.rs` files (immune to Windows 32 KiB argument limits), CI inventory
     check, `ops/ci/budget_check.py`, Web-backend `contract_proof.py`, Rust
     `ops/architecture-check`, and local Sonar guards (`rust:S2208` wildcard
     imports, `secrets:S2068` credential literals, changed Rust functions `<= 100` lines).
  2. **CI-parity Clippy, Unit & Gates (`--mode ci`, default)**: exact production and
     tests Clippy profiles from `.cargo/config.toml` scoped to affected workspace
     packages, unit tests (`--lib --bins`), Manifesto offline Apparatus gates when
     Manifesto changes, and `ops/tests` / `ops/tests/k6/tests` suites when ops or
     k6 files change.
  3. **Diff-line coverage (`--coverage` / `--mode full`)**: local `cargo llvm-cov`
     intersected with changed Rust lines via `ops/ci/pr_scope.py` (`>= 90%`).
  4. **Opt-in runtime checks (`--it <pkg>:<target>`, `--k6 <scenario>`)**: never
     wakes Docker or Kind unless explicitly requested under `local-runtime-lifecycle`.
- Prefer **one consolidated PR per coherent delivery wave** rather than sequential
  micro-PR chains that trigger redundant CI and `/k6-e2e` cycles. When multiple
  stories in a wave require `rustycog` SDK updates, combine them into a single
  upfront submodule bump.
- Keep `.githooks/pre-commit` fast (staged inventory, shard budgets, and
  `ops/ci/preflight.py --fmt-staged`) and `.githooks/pre-push` lightweight (Git LFS
  only); do not attach multi-minute Cargo or Docker runs to Git push hooks.

## Delivery and closeout

- Keep private workshop notes outside the vault. Consult product backlog
  material through Obsidian or QMD; never edit it directly or through wiki
  ingestion or link normalization.
- The primary session owns the handoff ledger, integration, Windows Cargo
  slot, and runtime leases. Give authorized workers the absolute ledger
  path, Git base, and evidence. Use separate worktrees for independent
  writers; reviewers receive the exact diff and do not edit it. Resume the
  same worker session on the same assignment. No intermediate orchestrator
  or Ensemble; a parallel lot owner is a root Build session. After two failed
  substantive attempts without verified progress, escalate. A third
  requires a distinct bounded hypothesis. Waits and missing permissions or
  infrastructure are not attempts.
- Inventory branches, worktrees, and submodules at start and closeout.
  Reuse the task branch and PR. Merge only after **CI scope and result**
  passes unless explicitly overridden for that PR and GitHub allows it.
  Direct push to `master` requires explicit task authorization, applicable
  validations, a fresh fetch, and normal fast-forward only. If rejected,
  report it and obtain consent before changing to the PR route.
- Integrate all useful authorized changes; exclude secrets, logs, runtime
  data, caches, and disposable tools. Inspect superseded work and preserve
  final fixes in conflicts; never use a blanket `ours` merge or mark a
  proposal Accepted implicitly. Validate the integrated content; do not call
  an unrun test or environment error a pass.
- Verify `origin/master` and the published commit before stopping unneeded
  workers, removing only the mission's branches/worktrees, and archiving any
  team. Verify refs, paths, and team inventory where applicable. Preserve
  other checkout changes and recoverable backups before authorized removal
  of any dirty tree. Report commit, remote ref, validation, and cleanup.
  If blocked, record the evidence and exact restart condition.
