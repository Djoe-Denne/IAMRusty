# oodhive agent instructions

## Architecture

- Start with the [accepted ADRs](docs/adr/README.md) and current contracts for
  the boundary you touch. Historical notes and proposed ADRs are not authority.
  Keep an unresolved conflict visible; do not silently change a decision.
- IAMRusty, Hive, Telegraph, and Manifesto are RustyCog hexagonal services.
  Keep domain rules and ports independent of HTTP, storage, and other adapters;
  compose dependencies in `setup`. Cross-service calls use outbound ports with
  HTTP or in-process adapters selected at the composition root.
  See [ADR 0100](docs/adr/0100-services-metier-hexagonaux-rustycog.md) and
  [ADR 0104](docs/adr/0104-outbound-overrides-composition-root.md).
- Keep authentication and authorization separate. Preserve the authenticated
  principal's authority across service boundaries and OpenFGA projections;
  never widen access with a UUID-only fallback. See
  [ADR 0305](docs/adr/0305-account-identity-trust-domain.md) and
  [ADR 0314](docs/adr/0314-principal-authority-through-openfga.md).
- Public platform users enter through the gateway with a bound browser
  session (opaque cookie reference and fresh operation proof). Do not expose
  a direct platform-user bearer route or reuse that session as a workload
  credential. See [ADR 0417](docs/adr/0417-browser-only-platform-user-access.md).
- Preserve service ownership and published event contracts. Use the
  [transactional outbox](docs/adr/0301-outbox-transactionnel-rustycog.md)
  and [Sentinel Sync projections](docs/adr/0303-sentinel-sync-worker-fga.md)
  where applicable. Load `rustycog` for platform wiring and
  `aiforall-new-service` before adding a service, shared event, or outbound port.
- Implement the current contract directly. Do not add legacy compatibility or
  migration paths unless required. Keep schema initialization; this does not
  authorize data deletion or environment resets.
- Use the [Rust architecture check](docs/guides/agent-workflows.md#rust-architecture-check)
  for placement, dependency, routing auth, RLS, and local YAML/workflow
  security diagnostics (`ARCH001`–`ARCH017`). Load `aiforall-security-rules`
  before modifying any `ARCH*` / `HARDENED-*` rule or allowlist, or if a
  security rule blocks a legitimate design (stop after 1 failed attempt — never
  thrash in a loop or silently weaken a rule).
- Run the mechanical CI shard-budget check (`python3 -B ops/ci/budget_check.py`)
  whenever adding or expanding k6 E2E scenarios (`catalog.json`), Rust
  integration test targets (`services/*/tests/`), or CI workflows. Never raise
  ceilings in `ops/ci/budget_check.py` to silence a violation without explicit
  user approval; split heavy scenarios or add and rebalance shards instead.

## Explore and verify

- Load `aiforall-mcp-workflow` before Rust exploration, impact analysis,
  symbolic edits or Web TypeScript graph queries.
  **Rust Code MCP is primary for Rust behavior, reuse and change impact**,
  even with a known file or symbol. Start with hybrid `search` for an unknown
  entry point or HIR (`who_uses`, `who_calls`, `calls_from`) for a known one.
  Use Serena for precise bodies, implementations, edits and diagnostics.
  Check tests separately; the graph can miss consumers.
- Apply this routing to delegated Rust work too. Pass the open question and
  any verified findings. Report the affected path and how it informed the
  decision, or the coverage gap and fallback. Index maintenance is not analysis.
  Local lookups need no graph detour. Use `ttsc-graph` for Web compiler facts,
  native grep for exact matches, QMD for notes and Context Mode for large outputs.
  See the [MCP operating rules](docs/guides/agent-workflows.md#mcp-and-context).
- Refresh the Rust hypergraph after canonical Rust or Cargo edits before using
  graph results or handing off. See the MCP rules for refresh and fallbacks.
  Do not bypass an unavailable Context Mode without the user's agreement.
- On Windows, run Cargo natively, one invocation per workspace at a time,
  with the configured 24 jobs and target directory. Keep every changed Rust
  function, including tests, at most 100 lines after `rustfmt`. Do not bypass
  lint limits or change the job count.
- Run `python -B ops/ci/preflight.py` (with `--coverage` when Rust code changes)
  and resolve all failures locally before the first PR push or `/k6-e2e`
  request. Never use GitHub Actions as an iterative lint, format, or unit-test
  debugger.
- Before starting Docker, Kind, WSL, or container-backed tests, load
  `local-runtime-lifecycle` and read the
  [runtime gates](docs/guides/agent-workflows.md#local-runtime-and-infrastructure).
  Runtime is on demand, approved local targets only. Track and clean up owned
  resources by ID; never prune or affect another lease. Production is out of
  scope. Docker/Compose runtime troubleshooting requires explicit approval.

## Product and delivery

- In OpenCode's `build` profile, refine approved stories into evidenced work,
  prioritize unblocked tasks, and handle routine work directly. When delegation
  is authorized, select the profile for the decision needed: `architecte` for
  an open service boundary, structural contract, or infrastructure choice;
  `test-engineer` for a gap in proof of an agreed behavior; and independent
  reviewers for the risks named by the delivery workflow. The architect
  returns system and code-level design before dependent tests or edits.
- Follow the [product workshop](docs/guides/product-story-workflow.md) and
  [delivery workflow](docs/guides/product-delivery-workflow.md). Change managed
  backlog entries through the Backlog CLI. Record both the backend k6 decision
  and the **Security boundary impact** triage (`none | touched`) before
  implementation; when a trust boundary is touched, state the exposed surface
  and 2–3 concrete abuse cases up front and prove them with failing negative
  tests before coding the fix, and verify the deployed k6 scenario when
  required.
- Show changed user-facing UI while feedback can still affect delivery and
  obtain feedback or an explicit waiver before finalizing. Use the
  [Web delivery guide](docs/guides/frontend-delivery.md).
- Work directly in the primary session; delegate only when authorized.
  Load `aiforall-parallel-delivery` for approved parallel waves. Default to
  **one consolidated PR per coherent delivery wave** (avoid sequential micro-PR
  chains; group any required `rustycog` submodule changes into one upfront bump).
  Start durable changes on a task branch from freshly fetched `origin/master`.
  By default, publish a PR and wait for **CI scope and result** before merging.
  Follow the [delivery and closeout rules](docs/guides/agent-workflows.md#delivery-and-closeout)
  for ownership, exceptions, and cleanup.
- Write new and revised documentation prose in English; preserve original
  source material and communicate with the user in their preferred language.

## Load specialized procedures when needed

- OpenCode project profiles and MCP scope:
  [OpenCode routing](docs/guides/agent-workflows.md#opencode-routing).
- Use `aiforall-context-ingest` only on an explicit request; use
  `aiforall-story-handoff` for an explicitly approved story handoff.
- Dockerfile → `docker-build-strategies`; Compose → `docker-compose-patterns`;
  host routing or DNS → `networking`; telemetry → `observability`.
  Load the matching skill by ID when it is absent from the advertised list.
