---
title: >-
  WorkConnect PR #142: OpenLDAP delivery, review decisions and provisioning handoff
category: references
tags: [iam, testing, workflow]
sources:
  - https://github.com/Djoe-Denne/IAMRusty/pull/142
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576
  - docs/contracts/organization-connections.md
  - docs/contracts/work-connect.md
  - docs/adr/0420-enterprise-provisioning-authority.md
  - docs/contracts/enterprise-provisioning.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
summary: >-
  What 19 subagents and the lead delivered, how 108 LDAP checks passed, why seven of eleven criteria are checked and where to resume directory synchronization.
provenance:
  extracted: 0.96
  inferred: 0.04
  ambiguous: 0.0
created: 2026-12-19
updated: 2026-12-19
---

# WorkConnect PR #142: OpenLDAP delivery and handoff

[[projects/aiforall/references/session-workconnect-s01-20261218|S01]] proved an existing account could sign in. [PR #142](https://github.com/Djoe-Denne/IAMRusty/pull/142) added administration, explicit signup, independent attempts and provider failure handling. See [[projects/aiforall/concepts/enterprise-ldap-sign-in|identity and access boundaries]] and the [user guide](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/functional/work-sign-in.md).

## What changed and why

- **Administration.** Choose an approved registration, save a versioned draft, Test against the provider, Finish in the initiating browser and activate separately. Recover uncertain writes by their original receipt. A failed replacement leaves the active version intact; rollback produces an untested draft. Suspension requires another verification. A revoked connection stays retired.
- **Account choice.** Login never starts signup. A missing provider email does not prove a manually entered address. An occupied address requires an existing sign-in, not automatic reassignment. Confirming a new signup commits the account, identity link and session together. Confirming a link on an established account stores no delegated credential.
- **Concurrency.** Independent form cookies and attempt keys keep tabs separate. Web Locks serialize initialization only. IAM's shared Login generation arbitrates password, GitHub and enterprise completions in PostgreSQL. First valid commit wins. A losing request must neither replace nor clear the winning session. Recheck admission after MFA.
- **Microsoft boundary.** The owner approved a dedicated reader per connection, bounded LDAPS lookup by UPN or sAMAccountName, GUID bind, exact authenticated SID and second matching lookup. A mutable name is insufficient. No Microsoft target was available. [Configuration and rotation](https://github.com/Djoe-Denne/IAMRusty/blob/00beac70/services/WorkConnect/README.md#microsoft-ad-ds-not-qualified).

## Review and implementation trail

The following groups cover the 19 direct child sessions. A review finding describes the snapshot reviewed; the integrated evidence below determines what was demonstrated.

1. **Exploration and architecture (2).** Identified the gap between existing service operations and browser journeys. Separated login, signup and directory authority. Recommended a distinct AD DS profile rather than changing the OpenLDAP identifier.
2. **Web administration, account journeys, design and frontend performance (4).** Scoped Finish recovery to its original Test, cleared stale success messages, kept reference expiry active during recovery and cancelled late redirects after navigation. MFA and recovery retain the original attempt key. The 78-image review found a removed-selection overlap. The owner approved the revised 84 synthetic screenshots across Carnet commun, Forge ouverte and Agora at desktop and mobile widths.
3. **IAM and bridge implementation (3).** Added shared Login arbitration, explicit signup with retained-cookie liveness checks, isolated LDAP forms and the opt-in AD DS adapter. A cookie left after logout is not evidence of a live session.
4. **Test engineering and independent test review (3).** Added a PostgreSQL contention witness and reconciled actual LDAP state by pod identity and entryUUID after uncertain acknowledgements. Required an effective Nova read plus denied suspension, not just a projection receipt. Kept hosted callback routes distinct from default mesh exposure.
5. **Correctness and Rust performance (2).** Reviewed enterprise signup session checks, bounded cleanup, shared nonblocking transaction locks for browser cleanup, independent OAuth cleanup and expiry of abandoned signup state. Request cleanup must not remove the Login generation arbitrating concurrent attempts.
6. **Security reviews (5).** Covered fixture restoration, signup and link expiry/conflicts, cross-method bootstrap, AD identity binding and reader verification. Retain the expiry-under-contention and terminal manual-address-conflict cases as regression targets. Static reviews did not establish Microsoft interoperability.

### Why CodeQL 118 mattered

SHA-256 compared the technical AD reader password in memory for rotation and duplicate detection. It was not the IAM user password store. Fast unsalted comparison was still inappropriate. `a6e466a2` uses Argon2id (19 MiB, two passes, parallelism one), independent random salts and a separate ephemeral catalogue salt for duplicate detection. Blocking verification holds permits until computation ends, including cancellation: two per connection, four globally. The operator still mounts the bind secret privately. [Alert 118](https://github.com/Djoe-Denne/IAMRusty/security/code-scanning/118) was fixed without dismissal.

## Evidence and failed attempts

- Local checkpoints: WorkConnect 36 unit and 3 protocol tests, Hive 23, IAM writer 18, composed IAM HTTP 29 (one optional OpenAPI case ignored), OAuth PostgreSQL 9. Web: 97 Login and 5 shared-reference browser cases, 103 unit tests, build and typecheck. Local lint excluded the existing `web/.tmp/` tree. Architecture check covered 47 crates.
- Hosted `50372973256`: projected member read failed. A stale negative decision was possible, not proven. The disposable Hive peer requested uncached decisions. Production cache behavior was not measured. `50382659507`: the combined unlinked assertion obscured the failing observation.
- `50387825426`: four Telegraph tests failed during startup of the same exited LocalStack fixture. All passed unchanged on targeted retry. That retry advanced the producer attempt before `50390639288` acquired its bundles. No scenario ran. A full third CI attempt restored a coherent set.
- `50396779973`: cancellation returned once with HTTP 400 and no session, but the reason check failed. The observation mixed unreadable JSON and wrong codes. `7dddde39` reads the finished POST and checks the envelope separately. No provider request was replayed. See [[projects/aiforall/skills/testing-k6-fixture-first|qualification procedure]].
- [Final k6 50403352576](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50403352576): **16 scenarios, 368/368 checks, 108/108 LDAP, 21 LDAP scenario k6 HTTP requests**. Five binaries from CI `50400442926` attempt **1**, head `7dddde39`, base `7fa50082`, tested merge `521d09d7`, RustyCog `ac75533b`. Catalogue and named checks matched. Sandbox, renderer, SAN restoration, both cleanup checks and final revision verification passed.
- Orion and Nova had one link each. One new account, one factor, no delegated credentials, no change to owner grants, no open sessions for the two accounts and no outstanding bridge proof. Live rename preserved identity. Disabled login and directory outage did not create sessions. Independent password login still required TOTP. Explicit membership allowed reading, not suspension.
- [CI attempt 2](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50400442926/attempts/2) passed after an IAM checkout TLS timeout. Rust new coverage 92.60%, duplication 0.31%. Web LCOV was separate; no independent Web Sonar verdict. CodeQL reported zero open PR findings.
- The owner authorized merging without waiting on the four-file **backlog-only** commit `10a95a9f`. [Merge 00beac70](https://github.com/Djoe-Denne/IAMRusty/commit/00beac70912c9ac949ab85b5b592c1f0ded74133) has the same tree as that tip. The application evidence belongs to `7dddde39`. Twelve commits changed 115 files (+8,703/−536), spanning services, Web, fixtures, tests, contracts and backlog.

## Acceptance and next work

Seven checks across four open items: STORY-024 E2/E3, STORY-024.02 E1/E2, STORY-025 E1/E2 and STORY-025.01 E2. Preserve the OpenLDAP scope of these observations. Missing: broader provider qualification, Microsoft AD DS and effective withdrawal of previously held rights despite alternate login and delayed projections. ADRs 0419 and 0421 remain Proposed.

Follow-up [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 and PR #144]] merged the dormant provisioning core on 2026-12-19. Its native OpenLDAP and interactive k6 evidence does not close the criteria above; see that record and its [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine agent contributions]] for the exact boundary.

**Suggested sequence, not implementation authorization.** ^[inferred] Start STORY-029.02 from [accepted ADR 0420](https://github.com/Djoe-Denne/IAMRusty/blob/00beac70/docs/adr/0420-enterprise-provisioning-authority.md) and its [provisioning contract](https://github.com/Djoe-Denne/IAMRusty/blob/00beac70/docs/contracts/enterprise-provisioning.md). STORY-029.01 is specification only and Done. Inspect the local `feat/story-029-02-provisioning-reducer` history from the primary checkout: `4447ff4e`, `78c601be`, `93a6e916`, `428442d1` (25 files, +5,637/−15 at inspection). These are reuse candidates, not merged evidence.

Read users, groups and memberships without writes. Require a consistent complete cut before inferring absence. Incomplete runs preserve the view and cursor. A complete nonempty-to-empty replacement needs explicit review. Explicit deactivation need not wait for that review. Newer active evidence and administrator approval are both required to lift a withdrawal. Keep SCIM (029.03) and mapping provenance (030.01) separate; both can proceed once shared contracts are stable. Then prove effective organization cutoff (031.01) across existing sessions and alternate methods while preserving unrelated access.

## Source boundary

OpenCode `ses_d75d4a8acffeSKA0bbd4n5LAKy` through `msg_28b6de131001MkVGWiqhXfMPWm`: 830 root records and 1,196 child records, 19 direct children, no further descendants. The narrative uses 161 user or assistant records with visible text, merged contracts, Backlog and delivery evidence. Earlier temporary ledgers and some local logs were lost; the reconstructed record does not replace those originals. This is a scoped distillation, not a transcript or full repository sync.
