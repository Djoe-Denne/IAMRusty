---
id: STORY-003.01
title: Enforce the one-minute reset email limit across sources
status: In Progress
assignee: []
created_date: '2026-11-22T15:53:59Z'
updated_date: '2026-11-28T13:52:10Z'
labels:
  - iam
  - backend-alignment
dependencies: []
documentation:
  - docs/guides/product-delivery-workflow.md
  - docs/contracts/iam-password-reset-email-cooldown.md
parent_task_id: STORY-003
priority: high
type: bug
ordinal: 22000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
STORY-003 E1. Use the IAM writer and transactional outbox to limit reset intents to one per normalized eligible address per minute. Enforce the separate send window in Telegraph, including replay and delayed intents. Preserve a fresh request after the approved two-minute pause for an unknown SMTP outcome. No mail provider change, password disablement, or change to unrelated email routes.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Known and unknown addresses receive the same acknowledgement. A request does not end sessions or lock the account.
- [ ] #2 IAM commits at most one reset intent per normalized eligible address per rolling minute. Telegraph prevents replay of an accepted event and blocks new SMTP submissions for that address for 60 seconds after confirmed relay acceptance, even when distinct queued events arrive together.
- [ ] #3 Definite pre-acceptance failure follows bounded retry. If acceptance is unknown, that event is not replayed, and a fresh request may send after a fixed two-minute pause. Interim requests never start a new IAM cooldown or delay the first eligible request after the pause. A late acceptance of the previous attempt may exceptionally put two relay acceptances less than one minute apart.
<!-- AC:END -->
