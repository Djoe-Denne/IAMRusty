---
id: STORY-022.04
title: Preserve browser session binding and revocation
status: Done
assignee: []
created_date: '2026-12-08T17:48:55Z'
updated_date: '2026-12-22T22:52:49Z'
labels: []
dependencies:
  - STORY-022.02
documentation:
  - docs/contracts/iam-browser-session.md
  - docs/adr/0417-browser-only-platform-user-access.md
parent_task_id: STORY-022
type: spike
ordinal: 41000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
E4, E7, E9. Keep the opaque browser credential, operation proof, current account authority and revocation decisions bound to the same session.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Keep the opaque credential and fresh operation proof. Reject stale or revoked authority, identity changes and reused proofs.
- [x] #2 A pending factor or uncommitted account change cannot establish a session. A copied reference grants no access without its browser proof.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for changes to browser admission, renewal or revocation. The public route remains browser-only under ADR 0417.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Verified and extended with mutating payload_hash & step-up freshness in crates/browser-session-proof (PR #178).
<!-- SECTION:FINAL_SUMMARY:END -->
