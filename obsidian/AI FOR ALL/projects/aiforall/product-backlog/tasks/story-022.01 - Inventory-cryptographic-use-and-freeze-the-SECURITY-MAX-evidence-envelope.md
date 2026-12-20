---
id: STORY-022.01
title: Inventory cryptographic use and freeze the SECURITY MAX evidence envelope
status: In Progress
assignee: []
created_date: '2026-12-08T17:48:54Z'
updated_date: '2026-12-20T10:11:03Z'
labels: []
dependencies: []
documentation:
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
type: spike
ordinal: 38000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E1, E8. Establish the baseline and qualify the experiment design before any application changes.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Inventory first-party and deployment-controlled cryptographic call sites, trust boundaries, protocols, providers, key custody and exceptions against a pinned revision.
- [ ] #2 Freeze the disposable test topology, expected outcome, eligible/hostile workload, measurements, seed, toolchain, cost basis and repeatable commands for later experiments.
- [x] #3 Document authoritative contracts, standards maturity and unresolved compatibility or common-mode risks without marking proposals as implemented.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Baseline: 4280ea35b97204eeee46a1064acb33484824f2b6 and RustyCog 3c712be9259f6a7c89aed6fd1a12da967da6c68e. Backend k6 E2E: no separate run for the inventory. Runtime evidence is tracked on the dependent items.

The baseline inventory inspected 1,827 source and configuration inputs and matched 969 files, including 440 fixtures. The functional checks and trust boundaries are in docs/contracts/cryptography-qualification.md. Performance planning and execution belong to STORY-036.
<!-- SECTION:NOTES:END -->
