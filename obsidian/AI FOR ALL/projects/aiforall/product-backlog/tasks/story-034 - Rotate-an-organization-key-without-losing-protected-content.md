---
id: STORY-034
title: Rotate an organization key without losing protected content
status: Done
assignee: []
created_date: '2026-12-12T15:59:33Z'
updated_date: '2026-12-20T15:21:49Z'
labels:
  - enterprise
  - business
dependencies: []
references:
  - >-
    obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks/story-023 -
    Enterprise-sign-in-directory-access-and-organization-encryption.md
documentation:
  - docs/contracts/organization-custody.md
  - https://docs.cloud.google.com/kms/docs/envelope-encryption
ordinal: 55000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As the key administrator, I want to change the active key version while retaining authorized access to earlier content and recoverable backups.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Technical work: [STORY-034.01](story-034.01%20-%20Rotate-key-versions-and-prove-backup-recovery.md)

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md) · [Envelope encryption example](https://docs.cloud.google.com/kms/docs/envelope-encryption)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - After a verified switch, new writes use the new version. Earlier records and backups remain readable while the necessary key versions are authorized.
- [x] #2 E2 - I can distinguish a successful switch from completed migration. An interrupted rotation can resume without losing content or duplicating it.
- [x] #3 E3 - Before retirement I can see unresolved dependencies, including backups. If an external key has been permanently destroyed, oodhive does not claim that dependent content is recoverable.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Rotation qualification tracked in STORY-034.01. New-write selection, historical migration, snapshot migration and irreversible provider loss require distinct evidence.

E1–E3: [auth-organization-custody](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) verified the switch before migration completion, subsequent writes, old dependencies, resumable rewrap and both snapshot generations. The native destruction control recorded an irrecoverable old-version dependency. The administrative Web view distinguishes switch, outstanding dependencies and completion. Updated merge and visual review remain open.

Rotation, dependency tracking and application snapshot recovery passed on [ad0a25c9](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599). The user-facing migration progress and recovery views await visual acceptance.

2026-12-20: The owner approved the synthetic rotation, partial loss and surviving-data views. The [hosted campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565) on merge c36ea9a9 separately verified the version switch, interruption, recovery, loss of a record and a backup copy, and rotation of the surviving dependencies.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
New writes follow the verified version. Rotation resumes in bounded batches. The administration view distinguishes remaining work from permanent loss, and the service refuses to certify an incomplete restore.
<!-- SECTION:FINAL_SUMMARY:END -->
