---
id: STORY-003.01
title: Enforce the one-minute reset email limit across sources
status: Done
assignee: []
created_date: '2026-11-22T15:53:59Z'
updated_date: '2026-11-29T12:36:46Z'
labels:
  - iam
  - backend-alignment
dependencies: []
documentation:
  - docs/guides/product-delivery-workflow.md
  - docs/contracts/iam-password-reset-email-cooldown.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/references/session-iam-recovery-delivery-20261129.md
parent_task_id: STORY-003
priority: high
type: bug
ordinal: 22000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
STORY-003 E1. Use the IAM writer and transactional outbox to limit reset intents to one per normalized eligible address per minute. Telegraph requests a durable admission decision from the IAM writer before submitting reset email. Interim requests do not start a new cooldown during the fixed two-minute recovery pause. No mail provider change, account lockout, session revocation, or change to unrelated mail.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Known and unknown addresses receive the same acknowledgement. A request does not end sessions or lock the account.
- [x] #2 IAM commits at most one reset intent per normalized eligible address per rolling minute. Telegraph prevents replay of an accepted event and blocks new SMTP submissions for that address for 60 seconds after confirmed relay acceptance, even when distinct queued events arrive together.
- [x] #3 Definite pre-acceptance failure follows bounded retry. If acceptance is unknown, that event is not replayed, and a fresh request may send after a fixed two-minute pause. Interim requests never start a new IAM cooldown or delay the first eligible request after the pause. A late acceptance of the previous attempt may exceptionally put two relay acceptances less than one minute apart.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery: [PR #63](https://github.com/Djoe-Denne/IAMRusty/pull/63). Native validation: 9 IAM cooldown tests, 11 Telegraph reset tests, and 8 Telegraph outbox tests passed. The coordinated test exercised IAM HTTPS, PostgreSQL, standard LocalStack SQS, Telegraph, and real SMTP. It reproduced absent final SMTP feedback and verified the 119/121-second sides with writer-clock fixture state. Two transport sources were admitted and the healthy relay phase observed 62.403 seconds between distinct confirmations with no additional submission in the first minute. No relay-provider or gateway deployment was qualified.

Hosted CI follow-up: added fail-closed authority tests and preserved the relay witness while resolving the changed-line Clippy diagnostics. Native Windows requalification passed 3 authority unit, 10 IAM cooldown, and 11 Telegraph reset tests. The latest fixture observed 62.422 seconds between confirmed acceptances. Both targeted Clippy passes had zero diagnostics on changed lines; the hosted gate remains authoritative.

Merged as 75f80a20. PR CI 46161056858 and master CI 46162354848 passed. The independent post-merge lint follow-ups were also green on the full master attempts 46172784584/4 and 46250253650. No provider or gateway rollout qualification was added.
<!-- SECTION:NOTES:END -->
