---
title: >-
  IAM delivery and password recovery session
category: references
tags: [iam, rust, testing, ci]
sources:
  - projects/aiforall/references/session-iam-recovery-agent-contributions-20261129.md
  - docs/adr/0316-password-recovery-session-liveness.md
  - docs/adr/0317-bounded-replica-session-admission.md
  - docs/adr/0318-password-reset-delivery-coordination.md
  - docs/missions/20261128-password-recovery-replica-qualification.md
summary: >-
  IAM delivery decisions, reset email and session revocation evidence, rollout limits, and CI recovery across one OpenCode session and 37 child agents.
provenance:
  extracted: 0.95
  inferred: 0.05
  ambiguous: 0.00
created: 2026-11-29
updated: 2026-11-29
---

# IAM delivery and password recovery session

This is the curated record of the OpenCode root and its 37 discoverable child sessions, through the ingestion request. See [[projects/aiforall/references/session-iam-recovery-agent-contributions-20261129|the individual contributions]] and [[projects/aiforall/product-stories|the product board]]. The source checkout was `3ce0bee1`; historical claims below identify their own revision or run.

## First delivery wave

- Explicit provider-link conflict handling and preservation of exact-address verification proof were separate backend tasks: [PR #42](https://github.com/Djoe-Denne/IAMRusty/pull/42) and [PR #45](https://github.com/Djoe-Denne/IAMRusty/pull/45). The hosted LINK campaign passed [67/67 checks](https://github.com/Djoe-Denne/IAMRusty/actions/runs/45241087507), including attested, false, and omitted proof, without switching the primary address or sign-in method. Refused-link no-mutation was verified by native HTTP/PostgreSQL tests.
- [PR #47](https://github.com/Djoe-Denne/IAMRusty/pull/47) delivered the backend profile slice with authenticated ownership and distinct omitted, set, and clear states. It excluded email modification. [PR #49](https://github.com/Djoe-Denne/IAMRusty/pull/49) delivered verification for saved profile addresses; proof for an exact address does not grant a sign-in method. [PR #48](https://github.com/Djoe-Denne/IAMRusty/pull/48) delivered the password-account TOTP activation slice with current-password and valid-code proof. These backend slices do not close the parent product stories or imply browser UI delivery.
- The `STORY-018` prerequisite check at `acadec83` found that individual project archival existed, but organization archive/unarchive and attribution of projects closed by that operation were missing. This was a planning blocker at that revision, not a negative test of a shipped reopening feature.
- A preparation specialist and a delivery owner are different roles. Independent root Build sessions own their lot through code and validation; native child agents provide scoped architecture, testing, and review. Keep worktrees independent and serialize native Windows Cargo invocations. [PR #46](https://github.com/Djoe-Denne/IAMRusty/pull/46) moved the default target to `I:` after the old drive ran out of space; the failed build ran no tests.
- The later IAM/Sentinel wave and its follow-ups landed through [PR #51](https://github.com/Djoe-Denne/IAMRusty/pull/51) and [PR #53](https://github.com/Djoe-Denne/IAMRusty/pull/53). The recorded Sentinel Sync result is a bounded property-testing pilot (`STORY-021`), not a claim that the full reconciliation surface was covered.

## Successful link reset: session admission

Requesting a reset is separate from committing a new password. ADR 0316 records the IAM-owned durable session epoch and renewal boundary. ADR 0317 adds PostgreSQL logical replication for ordinary gateway authorization and bounded IAM fallback when freshness is unprovable. A reachable but stale copy is insufficient: verify freshness, revocation and recovery after catch-up. When neither source can make a sufficiently fresh decision, protected admission fails temporarily.

[PR #62](https://github.com/Djoe-Denne/IAMRusty/pull/62) landed at `612a3bc5`. The [hosted qualification](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46144607978) observed the five-second bound across the tested direct, nested and mesh paths, and verified stalled replication, fallback or refusal, and catch-up with one worker. Aggregate fallback saturation and separately reserved IAM capacity remain rollout requirements. Owner-authorized `Done` on `STORY-003.03` and `.03.04` did not turn unchecked criteria into verified claims or authorize mesh activation.

## Anonymous reset requests: issuing and delivering email

`STORY-003.01` separately limits reset intents to one per normalized eligible address per rolling minute through IAM's writer transaction. Telegraph owns SMTP. IAM durably admits delivery before SMTP and blocks new submissions for 60 seconds after confirmed relay acceptance. Only definite temporary pre-acceptance rejection is eligible for bounded retry. An unknown outcome is never replayed and starts a fixed two-minute pause without advancing issuance cooldown. A late acceptance of the original ambiguous send may exceptionally put two acceptances less than a minute apart. ADR 0318 remains Proposed.

[PR #63](https://github.com/Djoe-Denne/IAMRusty/pull/63) landed at `75f80a20`. The final native requalification passed 3 authority unit, 10 IAM cooldown and 11 Telegraph reset tests; the coordinated implementation also passed 8 Telegraph outbox tests. The loopback fixture drove two distinct sources through real IAM, PostgreSQL, SQS protocol and SMTP. The healthy confirmations were 62.422 seconds apart, with no extra submission in the first minute. Missing SMTP feedback was observed; the 119/121-second boundary was exercised by backdating state on the writer, not by waiting two minutes. No production relay, gateway rollout, or browser interface was qualified by this fixture.

## Hosted CI and Sonar follow-up

- `cb4763cb` fixed the monolith startup `106/100` Clippy finding. The first hosted `master` attempt encountered a Docker Engine HTTP 500 while pulling the Hive PostgreSQL fixture. Hive recovered on the next attempt; partial reruns left build and coverage artifacts from different attempts, which k6 and coverage validation rejected. The [full fourth attempt](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46172784584/attempts/4) passed.
- The `104/100` finding was in `exercise_contract` in the IAM replica test. `3ce0bee1` extracted initial replication checks without changing their order or the negative path. [Master CI](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46250253650) passed on the first attempt, and [Sonar closed the finding](https://sonarcloud.io/project/issues?id=Djoe-Denne_IAMRusty&issues=AaIeyPmdGi5UNgFKgI6S).
- When a workflow enforces attempt provenance, a full rerun is the right recovery if partial reruns cannot reconstruct all artifact producers. Match lint findings by rule and symbol on the current revision; a shared rule and similar line count do not identify the same issue. ^[inferred]

Related: [[projects/aiforall/concepts/functional-catalogue-and-test-evidence]], [[projects/aiforall/skills/fixing-sonar-clippy-in-services]], [[projects/aiforall/aiforall|oodhive]].
