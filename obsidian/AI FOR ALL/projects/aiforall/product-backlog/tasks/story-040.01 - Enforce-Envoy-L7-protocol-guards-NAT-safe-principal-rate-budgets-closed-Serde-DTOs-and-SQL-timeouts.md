---
id: STORY-040.01
title: >-
  Enforce Envoy L7 protocol guards, NAT-safe principal rate budgets, closed
  Serde DTOs, and SQL timeouts
status: Done
assignee: []
created_date: '2026-12-20T19:45:08Z'
updated_date: '2026-12-22T19:54:43Z'
labels:
  - security
  - technical
dependencies: []
documentation:
  - docs/adr/0511-production-fortress-defense-in-depth-hardening.md
  - docs/adr/0510-web-e2e-coverage-and-contract-proof.md
  - docs/missions/20261221-story-037.md
parent_task_id: STORY-040
priority: high
type: task
ordinal: 84000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Harden the external L7 perimeter and application request parsers across all services with strict Envoy protocol settings, two-tier NAT-safe distributed Redis rate limiting, `#[serde(deny_unknown_fields)]` + collection bounds on all HTTP DTOs, and PostgreSQL query timeouts.

**Covers:** [STORY-040](story-040%20-%20Protect-legitimate-team-traffic-under-abuse-while-isolating-tenant-data-and-untrusted-plugins.md), E1 ([ADR 0511](../../../../../../docs/adr/0511-production-fortress-defense-in-depth-hardening.md) Pillar 6). **Delivery wave:** Wave 1 (Sweet Spot 80/20 — recommended first unblocked quick win). **Relative effort:** S/M (`~1.5 weeks`).

- Epic: [STORY-037](story-037%20-%20Harden-oodhive-into-a-defense-in-depth-production-fortress.md)
- Related: [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md) (E8 pre-Argon2id rate limits), [ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)

## Concrete Engineering Checklist & Pitfalls

1. **Envoy L7 protocol & payload caps (`ops/deploy/**/envoy*.yaml`, `ops/tests/k6/ci/config/envoy.yaml`):**
   - Set `headers_with_underscores_action: REJECT_REQUEST` on `common_http_protocol_options` to block underscore/hyphen header-smuggling ambiguities.
   - Enforce strict `:authority` virtual-host matching (reject unknown `Host` headers with `404`/`400`).
   - Set per-route `max_request_bytes` (`16 KiB` default for JSON control-plane APIs; explicit opt-in caps only where larger payloads are contracted) plus `stream_idle_timeout` and `request_timeout`.
2. **QoL-safe two-tier distributed rate limiting (`~+0.35 ms` edge budget):**
   - **Pitfall:** Global IP rate limits lock out 50-200 coworkers behind one enterprise firewall or campus NAT.
   - **Rule:** Apply IP and `/24` (IPv4) / `/64` (IPv6) Redis rate buckets **only** on unauthenticated routes (`/iam/api/auth/*`, `/iam/api/browser/login*`, password recovery, public invitation preview) *before* invoking 512 MiB Argon2id workers. Once `ext-authz` admits a session, key rate buckets on `(principal_iss, principal_sub)` and `organization_id` (using local Envoy token buckets to absorb normal bursts and avoid Redis hits on every static/read call).
3. **Closed Rust HTTP DTOs (`#[serde(deny_unknown_fields)]`) & SQL pool timeouts:**
   - Add `#[serde(deny_unknown_fields)]` and explicit string/vec length validation across HTTP request DTOs in `IAMRusty`, `Hive`, `Manifesto`, `Telegraph`, and `Lazaret`.
   - **Rollout trap:** Run `ops/ci/contract_proof.py` and replay twin transcripts ([ADR 0510](../../../../../../docs/adr/0510-web-e2e-coverage-and-contract-proof.md)) in CI so `web/` never sends an undeclared field that triggers `400/422`.
   - Configure `statement_timeout = '3s'` and `idle_in_transaction_session_timeout = '5s'` on `rustycog-db` runtime PostgreSQL pools (excluding migration Init jobs).
4. **Verification:** Extend `test_envoy_upstream_server_identity.py` / Helm static checks, DTO negative mutant tests, and `Backend k6 E2E: required` (`E1` verifying NAT-shared multi-principal concurrency passes while anonymous flood/oversized body/underscore header/unknown JSON field fail closed).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Envoy rejects headers with underscores, unknown :authority hosts, and JSON bodies exceeding per-route max_request_bytes caps across local, CI, and Helm deployment profiles.
- [x] #2 E2 - Distributed rate limiting throttles anonymous /auth/* floods by IP/subnet before Argon2id work while allowing concurrent authenticated principals behind a single shared NAT IP to operate unthrottled within their per-principal budgets.
- [x] #3 E3 - All public Rust HTTP request DTOs enforce #[serde(deny_unknown_fields)] and collection bounds (passing ADR 0510 contract proof), and runtime PostgreSQL pools enforce statement_timeout = 3s.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 81bf63c06bd3080d4d377846c29ddc92984d216f. Backend k6 E2E: required (STORY-040 E1; STORY-040.01 E1–E3). Start with bounded public ingress before authentication, without changing route eligibility or upstream identity. Qualify through deployed Envoy, then verify distributed NAT fairness, DTO bounds and runtime database settings separately. All criteria remain open pending evidence.

E1 verified on PR #164 (merged as 82527aae): CI 50838476176/1 (56/56 PASS, Sonar PASS) and hosted full k6 E2E run 50845155059 (all 6 Kind shards + edge-request-limits + Allure merge + verify-current PASS on merge 56925c43). E3 (closed Serde DTOs, nested bounds, RustyCog 33f619af runtime PostgreSQL statement_timeout=3s / idle_in_transaction_session_timeout=5s, and smoke/request-shape.js) staged on feat/story-040-01-runtime-dto awaiting CI and deployed k6 verification. E2 (distributed NAT-safe Redis quotas) remains open.

E3 verified and merged on master via PR #168 (c33b5e4f, CI 50901249851 54/54 PASS, SonarCloud 98.5% new coverage / 0 code smells, ADR 0510 contract proof 42/5/8/8, RustyCog 33f619af statement_timeout=3s / idle_in_transaction_session_timeout=5s, and hosted /k6-e2e run 50906203659 6/6 Kind shards PASS including smoke/request-shape.js + Allure PASS + verify-current PASS). E2 remains open on Draft PR #171 pending shared Redis TLS + ACL deployment wiring.

PR #171 merged into origin/master at 93ef07596a08ffa32d9463d34ed7c4e3d089b6ab (E2 shared Redis TLS + per-service ACL admission and NAT-safe per-principal budgets). Verified full CI 51027249701 (58/58 PASS), SonarCloud OK (95.2% new coverage, 0 code smells, 0.0% duplication), CodeQL PASS, and hosted 6-shard Kind /k6-e2e campaign 51030672569 PASS (6/6 shards, 21 cases, 709/709 checks, including auth-shared-nat-admission). All three acceptance criteria (E1-E3) are verified on master.
<!-- SECTION:NOTES:END -->
