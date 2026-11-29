---
title: STORY-003 delivery wave and agent contributions
category: references
tags: [reference, iam, testing, ci]
sources:
  - projects/aiforall/references/session-iam-recovery-delivery-20261129.md
  - projects/aiforall/references/session-iam-recovery-agent-contributions-20261129.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/64
  - https://github.com/Djoe-Denne/IAMRusty/pull/65
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/46283878558
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/46286177824
summary: The E3/E5/E6 OpenCode wave, its three Build owners and four new reviews, the Python scope correction, and exact-revision delivery and CI evidence.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-11-29
updated: 2026-11-29
---

# STORY-003 delivery wave and agent contributions

This continuation covers the coordinator discussion through the diagnosis of the post-merge Telegraph failure. Native session metadata showed 41 direct children of the coordinator: the 37 covered by the [[projects/aiforall/references/session-iam-recovery-agent-contributions-20261129|earlier inventory]] and four new PR #65 reviewers. The three Build owners were separate roots with no `parentID`, each using `openai/gpt-6.2-sol#medium` in its own worktree; none of these seven new contributors had children. This note distills their visible handoffs and the coordinator's revision-bound evidence. The earlier 37 contributions remain in their original note.

## Independent Build owners

- **E3 — session revocation and IAM fallback.** Specified Proposed ADR 0319, implemented the default-off IAM reserved lane and worker transport, and produced route, real PostgreSQL, and worker controls. The reserved-lane tests exercised shared admission, connection-pool isolation and server-side statement timeout. A separate hosted Python prototype accumulated selector, relay, provisioning, quota, ownership and topology helpers while its live entry point refused the mode. The user challenged whether those helpers had any caller. The Build removed the unused chain and extended the existing E2E with a single reader-connection outage case. See the [[projects/aiforall/skills/testing-the-behavior-not-the-harness|retrospective and prevention method]].
- **E5 — signed-in password change.** Added backend proof that an incorrect current password leaves the credential unchanged, and that a successful change sends no reset email and creates no session. Corrected the QA expectation while preserving reauthentication behavior. [PR #64](https://github.com/Djoe-Denne/IAMRusty/pull/64) merged at `b9ffb472`; the interface was not qualified.
- **E6 — recovery after password sign-in disablement.** Found temporary throttling but no durable password-only disablement. Proposed a durable per-account failure counter and latch serialized with password session issuance and verified reset. The disablement principle was accepted; ten failures was recommended, not approved. No implementation or test ran.

## Four independent reviews of PR #65

- **Correctness:** PASS for `b9ffb472..4097c019`. Checked incumbent compatibility, default-off behavior, bounded admission and reader restoration.
- **Security:** PASS for the same diff. Reviewed credential separation, HTTPS trust, exact route selection, fail-closed completion and scoped fixture fault injection.
- **Rust performance and concurrency:** PASS. Checked synchronous admission locking, detached permit ownership, bounded quarantine and default-off pool construction.
- **Test coverage:** PASS for the delivered scope. Bound the tests to the exact merge tree and verified that the hosted campaign reaches the new outage case. Recorded one low-priority gap: the real reserved PostgreSQL tests did not directly assert revocation for epoch mismatch or a missing user. That belongs to later reserved-path qualification. These were static reviews, not additional runtime runs.

## What shipped and what the runs proved

- [PR #65](https://github.com/Djoe-Denne/IAMRusty/pull/65) squash-merged at `d8370222`. The integrated tree was identical to the tested merge `f2c20f9c`, built by [CI run 46280718125](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46280718125), attempt 1.
- [Disposable E2E run 46283878558](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46283878558), attempt 1, verified that one worker fell back to IAM exactly once while its PostgreSQL reader could not connect. IAM's writer remained available. After restoration, the worker used the replica again with no additional IAM fallback. Independent campaign and packaging cleanup reported no owned resources running. This models reader login and connection loss, not a server shutdown or packet blackhole.
- The [automatic `master` run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46286177824) independently confirmed the outage and restoration at `d8370222`. Overall CI was red: LocalStack 3.0.2 exited before SQS became ready in the [Telegraph shard](https://github.com/Djoe-Denne/IAMRusty/actions/runs/46286177824/job/141420018706), before the email-verification test's business assertions. The underlying startup exception was unavailable. No retry or code change was made in that diagnosis.
- The live outage used the incumbent IAM route. It did not qualify the reserved live transport, aggregate capacity across two workers, or a rollout. The existing managed subtasks were already Done in their own scopes; the parent story was left open.

Related: [[projects/aiforall/references/session-iam-recovery-delivery-20261129]], [[projects/aiforall/concepts/functional-catalogue-and-test-evidence]], [[projects/aiforall/concepts/qa-proportionate-proof]].
