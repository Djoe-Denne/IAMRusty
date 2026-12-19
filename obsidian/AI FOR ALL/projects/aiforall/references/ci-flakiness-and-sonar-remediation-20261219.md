---
title: >-
  CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)
category: reference
tags: [testing, ci, k6, sonar, localstack]
sources:
  - services/IAMRusty/http/src/browser_session/guard.rs
  - services/IAMRusty/configuration/src/security.rs
  - ops/tests/k6/ci/config/iam.toml.in
  - ops/tests/k6/lib/browser-oauth.js
  - ops/tests/k6/scenarios/auth/work-ldap.js
  - ops/tests/k6/scenarios/auth/oauth-browser.js
  - rustycog/rustycog-testing/src/common/sqs_testcontainer.rs
  - web/src/features/sign-in/browserKey.ts
  - web/src/features/sign-in/PasswordRecoveryPage.tsx
  - ops/ci/web_coverage.py
summary: >-
  Forensic root causes of k6 E2E rate-limit/spacing flakes, LocalStack SQS exit-245 startup crashes, vitest-v8 negative BRDA counts, and Sonar S3699/Web coverage fixes in PR #149.
provenance:
  extracted: 0.92
  inferred: 0.08
  ambiguous: 0.0
created: 2026-12-19T18:00:00Z
updated: 2026-12-19T18:00:00Z
---

# CI Flakiness Root Causes and Sonar Remediation (PR #149 & rustycog #9)

This reference records why the hosted k6 E2E campaign, Telegraph SQS integration tests, Web coverage admission, and SonarCloud Quality Gate failed intermittently or persistently on `master`, and how PR #149 (`737d2089`) and `Djoe-Denne/rustycog#9` (`3c712be`) resolved them.

## 1. k6 E2E flakiness in `auth-work-ldap` (hardcoded per-IP challenge rate limit)

- **Observed failures**: Runs `50410422901` (`disabled-*`), `50463832321` (`revoked-mfa-no-session`), `50471690472` (`cancel-*`), `50489971175` (`unlinked-*`), and `50494655369` (`cancel-*`) all failed intermittently in `auth-work-ldap`.
- **Signature symptom**: `*-browser-return` and `*-no-session` passed (`main [role="alert"]` rendered on `/login/complete?method=work`), while all four completion checks (`*-one-completion`, `*-iam-status`, `*-iam-envelope`, `*-iam-reason`) failed together because zero `POST /iam/api/browser/complete` (or `POST /iam/api/browser/mfa`) requests were observed.
- **Root cause**:
  - `BrowserHttpContext::charge` (`services/IAMRusty/http/src/browser_session/guard.rs`) enforced a hardcoded tumbling 60-second window of **60 requests per IP** across both `POST /iam/api/browser/challenge` and `POST /iam/api/browser/enterprise/connections`.
  - `AuthRateLimitConfig` (`services/IAMRusty/configuration/src/security.rs`) defaulted to `source_limit = 30` per 60 seconds on callbacks, verification, password reset, and TOTP enrollment routes.
  - In the disposable Kind campaign, all 16 sequential scenarios originate from a single source IP (`127.0.0.1` through Envoy). Fast runners accumulated ~60+ challenge/discovery calls across `auth-browser-signup-setup` through `auth-work-ldap` inside one 60-second window.
  - Call #61 hit HTTP `429 too_many_attempts` on `POST /iam/api/browser/challenge`. `SignInPage.tsx` caught `too_many_attempts` and rendered `main [role="alert"]`, satisfying `*-browser-return`, without ever dispatching `POST /iam/api/browser/complete` or `POST /iam/api/browser/mfa`. Slower runners crossed the 60-second window reset and passed. ^[inferred]
- **Fix**:
  - Exposed bounded `browser_challenge_limit` (default `60`, preserving strict production defaults) on `AuthRateLimitConfig` and wired `BrowserHttpContext::charge` to `self.limiter.window()` and `self.limiter.browser_challenge_limit()`.
  - Configured `[security.rate_limit]` in `ops/tests/k6/ci/config/iam.toml.in` only (`source_limit = 200`, `browser_challenge_limit = 300`), keeping `account_limit = 10` and `disabled = false` so per-account throttling and rate limiting remain active.

## 2. k6 E2E flakiness in `auth-oauth-browser` (`final-logout`) and missing failure observations

- **Observed failure**: Run `50493354829` failed `auth-oauth-browser.final-logout` (`28/29` checks passed).
- **Root causes**:
  - `workers/ext-authz/src/iam_fallback.rs` enforces a **25 ms minimum dispatch spacing** on the reserved IAM session fallback lane. `ops/tests/k6/lib/browser-session.js` respected this with `CHECK_SPACING_MS = 50`, but `ops/tests/k6/lib/browser-oauth.js` issued `account` (`GET /iam/api/browser/account`) and `logout` (`POST /iam/api/browser/session-challenge` -> `POST /iam/api/browser/logout`) back-to-back with zero spacing.
  - In k6 v2.3.0, VU module globals (`let refusalObservation`, `let revokedMfaObservation`) are not shared with `handleSummary`, so previous refusal/logout diagnostic receipts were silently dropped on failure.
- **Fix**:
  - Added 50 ms `spacedEstablished` pacing on established-session operations in `ops/tests/k6/lib/browser-oauth.js`.
  - Ported Gauge-based observation transport (`observationGauges`, `recordObservation`, `observationSummary` in `ops/tests/k6/lib/summary.js`) to `work-ldap.js`, `oauth-browser.js`, and `ops/tests/k6/ci/campaign.py` so bounded refusal, revoked-MFA, and logout observations always reach `processes.json`.

## 3. Telegraph SQS integration test flakiness (LocalStack 3.0.2 `exit_code: 245`)

- **Observed failures**: CI runs `50407243792`, `50409558760`, and `50479719176` failed in `Coverage (Telegraph) / telegraph / tests / 0` with `LocalStack SQS fixture terminal; fixture={"exit_code":245, "oom_killed":false, "running":false, "status":"exited"}; startup_log_categories={"python_traceback":true, "ready_marker":false, "sampled_bytes":3791}`.
- **Root cause**:
  - `rustycog/rustycog-testing/src/common/sqs_testcontainer.rs` launched `localstack/localstack:3.0.2` without `SKIP_SSL_CERT_DOWNLOAD=1`, `SKIP_INFRA_DOWNLOADS=1`, `DISABLE_EVENTS=1`, or `EAGER_SERVICE_LOADING=1` (unlike `docker-compose.yml` and `ops/deploy/charts/kind-minimal/templates/localstack.yaml`).
  - In upstream LocalStack 3.0.2 (`localstack/services/infra.py` and `localstack/http/hypercorn.py`), `GatewayServer.__init__` calls `install_predefined_cert_if_available()` over the internet before binding port `4566`, while `start_runtime_components()` enforces a 15-second port-open timeout. Transient CDN/GitHub download delays caused a startup `TimeoutError` traceback and non-zero container exit before SQS became ready.
- **Fix**:
  - Added `SKIP_SSL_CERT_DOWNLOAD=1`, `SKIP_INFRA_DOWNLOADS=1`, `DISABLE_EVENTS=1`, and `EAGER_SERVICE_LOADING=1` to `sqs_testcontainer.rs` with unit regression `localstack_fixture_disables_network_downloads_and_eager_loads_sqs` in `Djoe-Denne/rustycog#9` (`3c712be`), and pinned the `rustycog` submodule (`160000` gitlink) in `AIForAll`.
- **Non-flake note**: The IAM integration failure in run `50448692127` (`services/IAMRusty/tests/work_connection_writer/enrollment.rs:125`) was a deterministic test bug (`intent = [8; 32]` colliding with hardcoded `[8; 32]`), already fixed on `master` in `dd3451c3`.

## 4. SonarCloud Quality Gate (`typescript:S3699`, Web coverage, and `vitest-v8` BRDA bug)

- **Open bug `typescript:S3699`**: `web/src/features/sign-in/browserKey.ts` initialized `let result: () => Completion<T> = () => { throw new BindingUnavailable(); };`. Because the initializer arrow function never returns, SonarJS flagged `resolve(result())` even after PR #147 wrapped the value in `Completion<T>`. Assigning `readResult = work(...)` before attaching `tx.oncomplete` eliminates the throwing stub and closes `S3699`.
- **Frontend coverage gap (`master` `new_coverage = 85.33%` < `90%`)**: Rust new code was already `91.93%`, while Web (`41` files) was `22.00%`. Adding `happy-dom` (`devDependency`) and 13 behavioral Vitest suites raised Web combined LCOV coverage to `85.79%` (`90.74%` lines, `81.04%` branches; 23 files, 148 tests), lifting projected `master` `new_coverage` to `91.37%`.
- **CI LCOV admission trap (`@vitest/coverage-v8` negative `BRDA`)**: `ops/ci/web_coverage.py` failed with `ValueError: Invalid BRDA taken value` because `@vitest/coverage-v8` emits `-2` on the implicit-else branch following a conditional `await` (`cond ? await a() : await b()` — upstream `vitest-dev/vitest#11690`) in `web/src/features/sign-in/PasswordRecoveryPage.tsx`. Hoisting the promise before a single `await` avoids the V8 range bug without relaxing LCOV validation.

## Verification evidence

- `Djoe-Denne/rustycog#9` (`3c712be`, CI `50515530666`): Format, Unit Tests And Coverage (172/172 local), Clippy, and SonarCloud all green.
- `Djoe-Denne/IAMRusty#149` (`737d2089`, CI `50515782306`): all CI jobs green, including `Web coverage` + admission, all 4 Telegraph SQS partitions, all IAM partitions, and SonarCloud Quality Gate `OK` (`0` issues, `97.4%` new coverage).
- Hosted k6 E2E (`50517114909`): full Kind campaign and revision verification passed green in 20m16s.

## Related pages

- [[projects/aiforall/skills/testing-k6-fixture-first|k6 : IaC et fixtures d'abord]]
- [[projects/aiforall/concepts/enterprise-ldap-sign-in|Enterprise LDAP sign-in]]
- [[projects/aiforall/concepts/rustycog-git-submodule|RustyCog git submodule]]
- [[projects/aiforall/aiforall|oodhive]]
