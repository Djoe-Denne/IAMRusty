---
id: STORY-034.01
title: Rotate key versions and prove backup recovery
status: Done
assignee: []
created_date: '2026-12-12T15:59:55Z'
updated_date: '2026-12-20T13:32:44Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.03
documentation:
  - docs/plans/story-022-security-max-qualification.md
  - https://docs.cloud.google.com/kms/docs/envelope-encryption
parent_task_id: STORY-034
type: task
ordinal: 72000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Track the active writing version separately from the versions required by stored records and backups.

**Covers:** [STORY-034](story-034%20-%20Rotate-an-organization-key-without-losing-protected-content.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-022.05](story-022.05%20-%20Qualify-the-SECURITY-MAX-TLS-encryption-and-key-custody-profiles.md)
- Depends on: [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md)

References: [Cryptographic qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md) · [Envelope encryption example](https://docs.cloud.google.com/kms/docs/envelope-encryption)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Verify concurrent writes, interruption and resumption across rotation. Older content remains readable only with the required authorization; unfinished migration is visible.
- [x] #2 E2 - Restore representative backups from before and after the switch. Show remaining key dependencies and report unavailable or permanently lost versions accurately.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E2). Prove verified version switches, resumable rewrap and independent restore of registered encrypted snapshots on the writer and real provider.

The [hosted case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) observed two versions, two rewrapped records, two snapshots, three completed restoration checks and a denied check. The real-provider native test it-7982c202b1cf4173b0e3b8127741e6f1 raced a write with rotation, resumed bounded batches and distinguished provider failure from permanent destruction of version 1 with a dependent backup. Application verification reads into isolated memory; no physical infrastructure restore is claimed.

Confirmed by [50600215599](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) on ad0a25c9. The writer recorded two versions, two rewrapped records, two retained snapshots, three successful restorations and a refused verification. The final revision check passed.

The [hosted custody run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50629433370) on merge `3c863265` passed all 71 `auth-organization-custody` checks. The dedicated key switched twice. After irreversible loss of version one, the surviving live record and two backup envelopes moved to version three. The lost record and copy remained visible as dependencies. A full restore was refused.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Verified concurrent writes and successful interruption recovery with real keys. Tested application snapshots before and after the switch, old dependencies, explicit loss of a required version and refusal to promise recovery of destroyed data.
<!-- SECTION:FINAL_SUMMARY:END -->
