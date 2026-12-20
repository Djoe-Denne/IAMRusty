---
id: STORY-036
title: Investigate IAM sign-in and authenticated request performance
status: Accepted intent
assignee: []
created_date: '2026-12-20T10:09:51Z'
labels: []
dependencies: []
documentation:
  - docs/contracts/password-verifier.md
type: spike
ordinal: 75000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Separate follow-up to STORY-022. The present delivery accepts the capacity limitation. Assess password sign-in and requests made through existing sessions separately, keeping Argon2id at 512 MiB and preserving the security, admission and revocation rules. Performance tests are outside the current delivery and must never run in GitHub CI. This entry does not authorize an execution.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 For an explicitly approved non-CI environment, distinguish simultaneous sign-ins, successful logins per second and authenticated requests, and identify the hardware and operating limits.
- [ ] #2 Establish whether the 60 successful logins per second objective is achievable without weakening authentication or revocation; record the remaining limitations and recommendations.
<!-- AC:END -->
