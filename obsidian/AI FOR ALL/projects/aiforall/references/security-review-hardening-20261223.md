---
title: >-
  Post-Fortress Security Review Hardening (PR #183 & rustycog #14)
category: references
tags: [security, rust, kubernetes, typescript, testing, ci, dpop, reference]
sources:
  - projects/aiforall/aiforall.md
  - projects/aiforall/concepts/ci-test-framework-and-artifact-custody.md
  - projects/aiforall/product-backlog/tasks/story-037 - Harden-oodhive-into-a-defense-in-depth-production-fortress.md
summary: >-
  Distills PR #183 and rustycog PR #14 security hardening across Kind, Rust, FIPS 204/205 PQ crypto, DPoP payload_hash, Web/MV3/Tauri, and the Goja double-stringify k6 lesson.
provenance:
  extracted: 0.88
  inferred: 0.1
  ambiguous: 0.02
created: 2026-12-23
updated: 2026-12-23
---

# Post-Fortress Security Review Hardening (PR #183 & rustycog #14)

Following delivery of the Production Fortress waves (`STORY-037`, PRs #176–#179), a full-stack security review and an independent counter-review audited the Kind/Kubernetes, Rust, and TypeScript/MV3/Tauri boundaries. All accepted findings and out-of-scope follow-ups were closed in one consolidated repository PR (**PR #183**, commit `8312e0c9`) plus one upstream SDK PR (**`Djoe-Denne/rustycog` PR #14**, tagged **`v0.1.1-security.1`** and pinned in the submodule).

## Key Architectural & Security Decisions

- **Kind, Kubernetes, Envoy, and IDS hardening (`K8S-01`..`K8S-07`):** Upgraded the Kind baseline to `v1.37.0` and tightened cluster/mesh network, IDS, Envoy, and SQL boundary policies so admission and runtime checks fail closed.
- **Rust core & `rustycog` SDK (`RUST-01`..`RUST-07`, `NEW-01`, `NEW-04`, `NEW-07`, `NEW-08`):** Hardened mTLS peer SAN handling, constant-time/memory hygiene, and shared SDK primitives upstream in `Djoe-Denne/rustycog` (`v0.1.1-security.1`) rather than patching around them locally.
- **Post-quantum dual signing (`STORY-022`):** Aligned dual cryptographic signatures with FIPS 204 / FIPS 205 parameters without breaking existing verifier contracts.
- **Strict mutating DPoP `payload_hash` enforcement (`NEW-02`):** `workers/ext-authz` enforces SHA-256 `payload_hash` binding on every mutating browser request (`POST`, `PUT`, `PATCH`, `DELETE`) and logs a closed-enum rejection stage (`browser_check_observation`) without leaking request bodies or tokens.
- **Web, MV3 verifier extension, and Tauri shell (`TS-01`..`TS-05`):** Tightened origin/CSP boundaries, manifest verification checks, and client-side trust assertions across the Web app, MV3 extension, and Tauri shell.
- **Continuous supply-chain gate:** Added `.github/workflows/supply-chain.yml` to enforce security and supply-chain policies on every PR alongside CodeQL Rust, CodeQL automation, and SonarCloud.

## Critical Engineering Lesson: Goja Map Ordering vs DPoP `payload_hash`

- **Symptom:** After enabling strict `payload_hash` validation in `ext-authz`, the hosted `enterprise-custody` k6 shard failed intermittently (~50% per `editor()` call) with `403` (`empty: true`, `browser_check_observation: payload_hash:117`) while all Node.js offline tests passed 100%.
- **Root cause:** k6 runs on **Goja** (a Go-based JS engine). `response.json()` returns nested objects backed by Go `map[string]interface{}` (such as `{ record, revision }` references returned by `save_draft` / `post_message`). Go intentionally randomizes map iteration order on every traversal. Because `ops/tests/k6/lib/browser-session.js` called `JSON.stringify(body)` twice—once in `prepare()` to hash `payload_hash` and again in `send()` to build the HTTP payload—half of the requests hashed `{"record":...,"revision":...}` while transmitting `{"revision":...,"record":...}`. ^[extracted]
- **Why local Node tests missed it:** V8 preserves deterministic JS object key insertion order across repeated `JSON.stringify()` calls. ^[inferred]
- **Durable rule for all k6 DPoP helpers:**
  1. Serialize any mutating request body **exactly once** before computing `payload_hash`, and pass that exact string verbatim across the HTTP / `page.evaluate()` boundary (`browser-session.js` and `browser-oauth.js`).
  2. Encode strings as **UTF-8** bytes before hashing (never Latin-1 `charCodeAt(0)`), so multi-byte characters (such as `'é'`) hash identically to the wire payload.
  3. Hash bodyless mutating requests (such as `DELETE` with `body === undefined`) as `""` rather than `"{}"`.
  4. Test helpers offline with synthetic objects whose `toJSON()` alternates key order on each invocation (`browser-link.test.mjs`, `browser-oauth.test.mjs`).

## Verification Evidence (Commit `8312e0c9`, PR #183)

All static, unit, SAST, SonarCloud, and hosted Kind k6 E2E shard checks were verified on commit `8312e0c9` prior to documentation closeout:

- **CI (`51414432246`):** 57/57 jobs PASS, SonarCloud Quality Gate PASSED, Playwright Web E2E 4/4 PASS.
- **Security workflows:** `CodeQL Rust` (`51414432110`) PASS, `CodeQL automation` (`51414432055`) PASS, `Supply-chain and security policy checks` (`51414432045`) PASS, `Workflow security` (`51414432035`) PASS.
- **Hosted Kind k6 E2E (`51417941428`):** All 6/6 shards PASS on `8312e0c9` — `browser-account`, `browser-protection`, `transport-oauth`, `enterprise-ad`, and `enterprise-custody` (178/178 checks) passed on attempt 1; `enterprise-ldap` (217/217 checks) passed on attempt 3 after two transient runner/setup blips. Note: `Merge Kind shards` enforces same-attempt artifact custody (`*-<run_id>-<attempt>`), so a `--failed` partial rerun on attempt 3 does not re-download attempt-1 shard artifacts even when all 6 shards succeeded on the same commit.

## Related Pages

- [[projects/aiforall/aiforall|oodhive platform overview]]
- [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI Test Orchestration Framework and Attested Artifact Custody]]
- [[projects/aiforall/concepts/rustycog-git-submodule|rustycog Git Submodule]]
- [[projects/aiforall/references/ci-flakiness-and-sonar-remediation-20261219|CI Flakiness Root Causes and Sonar Remediation]]
