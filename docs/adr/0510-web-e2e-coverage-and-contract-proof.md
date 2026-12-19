# ADR 0510: Count Web browser E2E in admitted LCOV and verify Web-backend wire contracts formally

- **Status:** Proposed
- **Reality:** Implemented
- **Decision owner:** oodhive repository owner
- **Date:** 2026-12-19
- **Relation to [ADR 0417](0417-browser-only-platform-user-access.md), [ADR 0501](0501-qualite-fmt-clippy-sonar.md), [ADR 0504](0504-validation-fonctionnelle-linux-k6.md), and [ADR 0509](0509-independent-web-quality.md):** Complements backend functional k6 and existing Web quality gates without replacing real service integration tests ([ADR 0200](0200-it-infra-reelle-rustycog-testing.md)) or deployed Envoy/Kind verification.
- **Contract:** [`docs/contracts/web-e2e-coverage-and-contract-proof.md`](../contracts/web-e2e-coverage-and-contract-proof.md)

## Context

The Web application (`web/`) previously split verification across Vitest unit
tests (`happy-dom`) and ten Playwright browser journeys (`web/e2e-login/`), but:

1. **Sonar coverage ignored real browser journeys.** `ops/ci/web_coverage.py`
   only admitted LCOV emitted by `vitest run --coverage`, leaving all Playwright
   browser journeys at 0% in the admitted LCOV artifact and forcing redundant
   synthetic DOM unit tests to satisfy new-code coverage gates.
2. **Stateless OpenAPI mock servers fail oodhive's browser protocol.** Under
   ADR 0417, platform user Bearer credentials are excluded; `browserClient.ts`
   executes a stateful two-step ES256 DPoP challenge/proof handshake with RFC
   7638 JWK thumbprints, single-use nonces, and `ETag` optimistic-concurrency
   headers (`work-admin`). Per-spec `page.route` JSON literals drifted from
   Rust response types (omitting required `ProjectResponse` and `Receipt`
   fields).
3. **Plain code generation does not prove cross-field or numeric refinements.**
   JavaScript's `Number.isSafeInteger` enforces `<= 2^53 - 1`
   (`9_007_199_254_740_991`), whereas Rust `u64`/`i64` handlers accepted values
   up to `i64::MAX` (`2^63 - 1`). Frontend parsers also enforce cross-field and
   HTTP-header invariants such as `(state === "enabled") === (active_revision !== null)`,
   `active_revision <= revision`, and `ETag === "\"" + version + "\""`.

## Decision

1. **Unified admitted Web LCOV (`Vitest + Playwright CDP V8`).** Capture V8
   script coverage from Chromium during `web/e2e-login/` execution
   (`resetOnNavigation: false`), remap V8 offsets to original TypeScript AST
   locations via `ast-v8-to-istanbul` and Vite source maps, and merge the
   resulting coverage map by source location (`@vitest/istanbul-lib-coverage`)
   with Vitest's unit coverage map into a single deduplicated `web/coverage/lcov.info`.
   Bind `@playwright/test`, `web/playwright.login.config.ts`, and
   `web/tooling/merge-coverage.mjs` SHA-256 digests in `ops/ci/web_coverage.py`
   receipts alongside Vitest.
2. **Stateful Contract Twin (`web/tooling/contract-twin/`).** Provide an in-repo
   loopback Node HTTP contract twin compatible with Vite's `AIFORALL_DEV_API`
   proxy for both Playwright E2E and offline `npm run dev`. The twin verifies
   cryptographic ES256 DPoP proofs, tracks challenge nonces and `ETag` version
   transitions, validates every request and response fail-closed against
   `contracts/web-backend-contract.json`, and records deterministic interaction
   transcripts.
3. **Four-layer mathematical and differential compatibility proof.**
   - **Layer 1 (Decidable regular-tree schema subtyping):** `ops/ci/contract_proof.py`
     proves set inclusion `Schema(Req_FE) <= Schema(Req_BE)` and
     `Schema(Resp_BE) <= Schema(Resp_FE)` with distributive sum-type DNF
     expansion and explicit IEEE-754 safe-integer interval checks.
   - **Layer 2 (`QF_BOOL + QF_ENUM + QF_IDL` refinement implication):** Prove
     `UNSAT(Premises_BE & !Refinement_FE)` over integer difference logic
     (Bellman-Ford over totally unimodular difference constraints) and discrete
     discriminants, backed by a 100%-kill contract mutation self-test.
   - **Layer 3 (Safe-integer Rust boundary & differential codec conformance):**
     Bound JSON numeric fields on `Hive` work-connection HTTP endpoints to
     `MAX_SAFE_JS_INTEGER` (`9_007_199_254_740_991`) fail-closed, and test real
     Rust `serde_json` serializers/deserializers and real TypeScript `web/src/`
     decoders against shared boundary corpuses and negative mutants.
   - **Layer 4 (Stateful transcript replay):** Replay canonical twin interaction
     transcripts directly through real Rust HTTP routers and DTO codecs in
     `cargo test`.

## Alternatives and consequences

- **Stoplight Prism and JVM OpenAPI Generator (rejected):** Stateless schema
  mocking cannot compute JWK thumbprints, verify ES256 DPoP signatures, or step
  `ETag` CAS versions, and JVM server stub generation conflicts with RustyCog's
  hexagonal `RouteBuilder` and zero-bloat Web dependency policy.
- **External Pact Broker (rejected):** Both consumer (`web/`) and providers
  (`IAMRusty`, `Hive`, `Manifesto`) live in one monorepo; replaying committed
  and twin-verified transcripts directly in `cargo test` achieves consumer-driven
  verification with zero external infrastructure or FFI dependencies.
- **Deployment boundaries remain distinct:** Browser tests against the Contract
  Twin prove frontend behavior and wire-model compatibility, not TLS, Envoy
  `ext_authz` route precedence, or Postgres transactions; `web/e2e/delivery.spec.ts`,
  Rust `rustycog-testing` ITs, and Linux/Kind k6 scenarios remain mandatory for
  those layers.
