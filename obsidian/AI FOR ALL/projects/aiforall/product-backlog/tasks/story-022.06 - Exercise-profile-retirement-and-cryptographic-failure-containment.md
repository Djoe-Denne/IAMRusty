---
id: STORY-022.06
title: Exercise profile retirement and cryptographic failure containment
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-20T09:36:59Z'
labels: []
dependencies:
  - STORY-022.04
  - STORY-022.05
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 43000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E6, E7, E8, E9. Integrate the qualification decisions, capacity and surviving guarantees across the isolated failure matrix.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Demonstrate a progressive test-profile cutover, emergency key rotation, whole-profile retirement and refusal of implicit fallback; document required CI negative cases for unapproved primitives, parameters and configurations.
- [ ] #2 Run each synthetic failure scenario from the qualification plan, including separate family and key failures, database/backup exposure, pepper, session registry/cache, provider outage and token theft; document verified remediation and residual risk.
- [ ] #3 Record measured capacity, versioned decisions and user impact across all candidates, including a no-qualification decision when requirements cannot all be met. Keep legacy backfill and production rollout out of scope.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for deployed rotation and recovery. Use disposable profiles and offline negative policy tests for rejection and retirement. Preserve all earlier qualification boundaries; unsupported profiles must remain disabled.

Release tests in ops/crypto/qualification/src/bin/sessions/rotation.rs exercised bounded overlap, immediate key replacement, whole-profile retirement, reactivation only at a new epoch and refusal of partial issuance. ops/crypto/test_policy.py exercised mandatory CI policy rejection for changed production inputs. See docs/contracts/cryptography-results.md. This is a test-profile exercise. Separate hardware, backup, live user journeys and the full containment matrix remain unqualified.
<!-- SECTION:NOTES:END -->
