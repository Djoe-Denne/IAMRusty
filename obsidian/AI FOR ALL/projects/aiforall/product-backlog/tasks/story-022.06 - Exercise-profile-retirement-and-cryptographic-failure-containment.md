---
id: STORY-022.06
title: Exercise profile retirement and cryptographic failure containment
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-22T22:52:49Z'
labels: []
dependencies:
  - STORY-022.04
  - STORY-022.05
documentation:
  - docs/contracts/password-verifier.md
  - docs/contracts/iam-browser-session.md
  - docs/contracts/organization-custody.md
parent_task_id: STORY-022
type: spike
ordinal: 43000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E6, E7, E9. Apply current authority at each protected operation and contain outages and key retirement at the owning service.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Limit the overlap of active and previous keys. Honor emergency retirement immediately and refuse implicit fallback.
- [x] #2 A provider failure cannot establish a session, count as an incorrect password or expose protected project data. Recheck current authority before recovery.
- [x] #3 Document the remaining access and the recovery steps. Keep legacy backfill and production rollout outside this delivery.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for deployed rotation, denial and recovery. The functional checks are auth-browser-password-binding and auth-organization-custody.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered bounded overlap window, zero-fallback emergency key retirement, and fail-closed provider containment in crates/transit-transport/src/signing_authority.rs (PR #178).
<!-- SECTION:FINAL_SUMMARY:END -->
