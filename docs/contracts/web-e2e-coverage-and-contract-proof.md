# Web E2E Coverage and Semi-Formal Frontend-Backend Contract Proof

- **Status:** Proposed / Implemented
- **Companion ADR:** [ADR 0510](../adr/0510-web-e2e-coverage-and-contract-proof.md)
- **Related contracts:** [`iam-browser-session.md`](iam-browser-session.md), [`web-signup-account.md`](web-signup-account.md), [`web-password-recovery.md`](web-password-recovery.md), [`organization-connections.md`](organization-connections.md)

## 1. Scope and non-goals

This contract specifies:

1. How Chromium Playwright journeys (`web/e2e-login/`) contribute AST-accurate
   line, function, and branch hits to the canonical Sonar LCOV artifact
   validated by `ops/ci/web_coverage.py`.
2. How the **Stateful Contract Twin** (`web/tooling/contract-twin/`) simulates
   `IAMRusty`, `Hive`, and `Manifesto` over real HTTP behind `AIFORALL_DEV_API`
   without drifting from Rust wire types or weakening ADR 0417 DPoP guarantees.
3. How compatibility between Frontend TypeScript models/decoders and Backend
   Rust HTTP handlers/DTOs is formally proven and differentially verified across
   four layers without adding third-party Cargo, npm, or Python packages.

Non-goals: replacing `web/e2e/delivery.spec.ts` (Envoy static/header routing
smoke), `rustycog-testing` database/OpenFGA integration tests (ADRs 0200-0201),
or Linux/Kind k6 campaigns (ADR 0504).

## 2. Unified Web LCOV Pipeline (`ops/ci/web_coverage.py`)

### 2.1 Producer sequence

1. `vitest run --coverage` executes fast unit and contract conformance suites,
   emitting `web/coverage/coverage-final.json` seeded with the complete
   `web/src/**/*.{ts,tsx}` (excluding `*.test.{ts,tsx}` and `*.d.ts`) zero-hit
   file inventory.
2. `playwright test --config playwright.login.config.ts` executes browser E2E
   journeys with `AIFORALL_E2E_COVERAGE_DIR` pointing to
   `web/coverage/.e2e-v8`. A shared Playwright fixture
   (`web/e2e-login/coverageFixture.ts`) records Chromium V8 precise script
   coverage (`resetOnNavigation: false`) for `/src/` modules across full-page
   navigations.
3. `node ./tooling/merge-coverage.mjs` merges V8 ranges per module URL
   (`@bcoe/v8-coverage`), extracts inline Vite source maps, remaps V8 offsets
   to TypeScript ESTree nodes (`vitest/node` `parseAstAsync` +
   `ast-v8-to-istanbul`), merges the resulting Istanbul coverage map by source
   location (`@vitest/istanbul-lib-coverage`) into Vitest's coverage map, and
   writes a single deduplicated `web/coverage/lcov.info` with repository-relative
   POSIX `SF:web/src/...` paths.

### 2.2 Admission invariants

`ops/ci/web_coverage.py` (`SCHEMA = "aiforall.ci-web-coverage/v2"`) rejects any
artifact where:

- Any non-test file under `web/src/` is missing or duplicated in `lcov.info`.
- Any `FN`/`FNDA`, `DA`, or `BRDA` record contradicts `FNF`/`FNH`, `LF`/`LH`,
  or `BRF`/`BRH`.
- Any tool identity or configuration digest differs between `create` and
  `admit`: Node version, `vitest` version, `@playwright/test` version, and
  SHA-256 hashes of `web/package.json`, `web/package-lock.json`,
  `web/vitest.config.ts`, `web/playwright.login.config.ts`, and
  `web/tooling/merge-coverage.mjs`.

## 3. Stateful Contract Twin (`web/tooling/contract-twin/`)

- Listens on loopback HTTP (`127.0.0.1`) behind Vite's existing
  `AIFORALL_DEV_API` proxy (`/iam`, `/hive`, `/manifesto`).
- Verifies real ES256 `dpop+jwt` proofs via WebCrypto (`crypto.subtle.verify`),
  RFC 7638 EC P-256 JWK thumbprint binding, single-use 32-byte pending nonces
  (`/iam/api/browser/challenge`) and 73-byte established-session envelopes
  (`/iam/api/browser/session-challenge`), `htm`, `htu`, `Origin`, and absence of
  `Authorization` or `ath`.
- Enforces `contracts/web-backend-contract.json` schemas and cross-field
  refinements on every incoming request and outgoing response. Any violation
  is recorded and fails the test suite (`GET /__twin/state`, `POST /__twin/reset`).
- Exposes `npm --prefix web run dev:twin` for offline UI development and design
  reviews across all three approved appearances.

## 4. Four-Layer Mathematical & Differential Proof

### 4.1 Layer 1 — Regular-Tree Schema Subtyping (`ops/ci/contract_proof.py`)

For every operation $e$ in `contracts/web-backend-contract.json`:

$$\text{Schema}(Req_{FE}(e)) \subseteq \text{Schema}(Req_{BE}(e)) \quad\land\quad \text{Schema}(Resp_{BE}(e)) \subseteq \text{Schema}(Resp_{FE}(e))$$

The prover decides inclusion over finite regular JSON trees with width/depth
record subtyping (`additionalProperties: false` for `#[serde(deny_unknown_fields)]`),
closed integer intervals bounded by IEEE-754 `MAX_SAFE_INTEGER`
($2^{53} - 1 = 9\,007\,199\,254\,740\,991$), string length/UTF-8-byte/format
lattices, and distributive DNF atomization over discriminated union tags and
booleans. Any failure emits an explicit counterexample value $w \in P \setminus C$.

### 4.2 Layer 2 — `QF_BOOL + QF_ENUM + QF_IDL` Refinement Implication

Cross-field and HTTP-header invariants are encoded as quantifier-free boolean,
enum, and integer-difference-logic formulas ($x - y \le c$, $l \le x \le u$).
`ops/ci/contract_proof.py` expands $\text{Premises}_{BE} \land \neg\text{Refinement}_{FE}$
to DNF and runs Bellman-Ford negative-cycle detection on each branch. Because
difference-logic constraint matrices are totally unimodular, integer
unsatisfiability is decided exactly; any satisfiable branch returns concrete
integer witness assignments.

`python3 -B ops/ci/contract_proof.py verify --contract contracts/web-backend-contract.json --verify-mutations`
also executes a built-in suite of synthetic contract mutations and requires a
100% mutant rejection rate.

### 4.3 Layer 3 — Rust Safe-Integer Guard & Differential Codec Equivalence

- `services/Hive/http/src/handlers/work_connections.rs` enforces
  `1..=9_007_199_254_740_991` on `If-Match` `version`, `revision`,
  `configuration_version`, and `expires_at` (`400 Bad Request` on violation) and
  verifies that serialized `WorkReply` JSON contains no integer outside
  `[-(2^53 - 1), 2^53 - 1]` (`503 Service Unavailable` fail-closed).
- Rust conformance tests (`hive-http`, `manifesto-application`, `iam-http`) and
  TypeScript conformance tests (`web/tooling/contract-conformance.test.ts`)
  validate actual `serde_json` outputs and actual `web/src/` parsers against
  shared boundary payloads and negative mutants.

### 4.4 Layer 4 — Canonical Transcript Replay

`contracts/web-backend-contract.json` embeds canonical request/response
transcripts covering Manifesto public project reads, IAM browser DPoP sign-in /
account / recovery envelopes, and Hive work-connection CAS mutations. Both
TypeScript production parsers and real Rust Axum routers / DTO codecs replay
and verify these transcripts in CI.

## 5. Story-Linked Allure Reporting (`ops/ci/web_allure.py`)

- Every Playwright test in `web/e2e-login/*.spec.ts` carries one or more native
  Playwright `{ tag: ["@STORY-XXX", ...] }` annotations referencing canonical
  product backlog entries under
  `obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-*.md`.
- `web/tooling/run-merged-coverage.mjs` sets `AIFORALL_PLAYWRIGHT_JSON_REPORT`
  so Playwright writes `web/coverage/playwright-e2e.json` alongside V8 coverage
  with zero additional npm dependencies.
- `web-coverage-admission` runs `ops/ci/web_allure.py project --require-stories`,
  rejecting any untagged or unknown `@STORY-*` test and emitting strictly
  allowlisted Allure 2 `*-result.json` files (`parentSuite: "Web E2E"`, `suite`,
  `epic`, `feature`, `story`, `tag`) without raw Playwright stacks, stdout,
  cookies, or attachments.
- On `master` pushes, `e2e-pages-stage` merges the sanitized Web E2E Allure
  results into the staged k6 E2E report (which emits matching `epic`/`story`
  labels per k6 scenario) and regenerates the unified GitHub Pages Allure HTML
  using the pinned Allure CLI from `ops/tests/k6/ci/allure.lock.json`.
