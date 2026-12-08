---
id: STORY-022.02
title: Qualify Argon2id profiles and the non-exportable password pepper
status: Accepted intent
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-08T17:49:15Z'
labels: []
dependencies:
  - STORY-022.01
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 39000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E2, E7, E8. Compare all six memory profiles and tune t/p with fixed RFC 9106 controls under the same synthetic load.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Measure the full password matrix, provider throughput and latency, memory bandwidth, CPU, RSS, queueing, hostile-load behavior and cost; document attacker assumptions and compare offline resistance without invented probabilities.
- [ ] #2 Prove the no-intermediate storage boundary, separate protected key, progressive rehash and pepper rotation/reset, and that throttle, outage or stale proofs cannot bypass writer or factor policy.
- [ ] #3 Produce a profile recommendation, operating capacity envelope or explicit no-qualification decision against the documented 60 logins/s and latency objectives.
<!-- AC:END -->
