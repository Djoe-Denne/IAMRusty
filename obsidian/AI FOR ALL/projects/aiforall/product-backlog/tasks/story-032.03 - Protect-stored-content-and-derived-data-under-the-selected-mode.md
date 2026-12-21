---
id: STORY-032.03
title: Protect stored content and derived data under the selected mode
status: Done
assignee: []
created_date: '2026-12-12T15:59:55Z'
updated_date: '2026-12-21T00:58:17Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.02
  - STORY-033.01
documentation:
  - docs/contracts/organization-custody.md
  - https://docs.cloud.google.com/kms/docs/envelope-encryption
  - docs/contracts/private-project-materials.md
parent_task_id: STORY-032
type: task
ordinal: 71000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Apply the approved coverage matrix at data owners and processing boundaries. Give each organization independent protection even when the platform manages shared key infrastructure.

**Covers:** [STORY-032](story-032%20-%20Choose-who-controls-encryption-when-I-create-an-organization.md), E2–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-032.02](story-032.02%20-%20Apply-the-selected-encryption-mode-during-organization-creation.md), [STORY-033.01](story-033.01%20-%20Qualify-an-organization-scoped-external-KMS-connection.md)

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md) · [Envelope encryption example](https://docs.cloud.google.com/kms/docs/envelope-encryption)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Verify storage and authorized recovery for every covered category, including indexes, embeddings, generated results and backups. Demonstrate separation from personal accounts and other organizations.
- [x] #2 E2 - Verify protected searches and AI processing respect the selected mode. No unsupported storage or processing path may be advertised as protected or silently accept plaintext persistence.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E2). The Manifesto writer, protected project reads and bounded search require the real Hive custody command, Transit, and current organization access. Unimplemented content surfaces must remain closed.

At [c64cb746](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) the actual Manifesto project writer retained one opaque reference and the Hive writer reported distinct keys and nonces for current and historical data. Authorized project search, denial and two application snapshots were exercised. Native tests used synthetic records for the other categories. Those records do not exercise separate messaging, attachment, vector or inference services. Keep the cross-application examples open.

The [hosted custody run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50629433370) on merge `3c863265` passed all 71 `auth-organization-custody` checks. A temporary fault blocked one Hive confirmation. The new reference remained unreadable and the preparation stayed out of the inventory. The dispatcher reconciled the same committed revision without a second edit. This verifies project text only. Other product data categories still need independent evidence.

PR #162: Backend k6 E2E: required. E1–E2: The project owner and private Hive capability cover immutable messages, chunked small attachments, author-only drafts, sparse vectors, search, summary requests and generated results. The native writer test checks atomic rollback. The custody shard additionally requires a physical PostgreSQL copy and isolated restore. See docs/contracts/private-project-materials.md. External mailboxes, generic third-party inference and separate production schedulers have no qualification.

PR #162, E1/E2. Backend k6 E2E: required. [Run 50702147225](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50702147225) passed 128/128 auth-organization-custody checks on merge 3dfa82b5, head 03edda08. The deployed Manifesto editor and Hive custody peer covered messages, small attachments, drafts, project history, protected indexes, sparse sentence vectors, deferred questions, local extractive results and application snapshots. The enterprise writer held 11 material records under 11 distinct wrapped keys across eight purposes and ten material copies. Both platform scopes passed the same editor operations during enterprise refusal, with nine shared material backup copies. Independent checks covered personal and foreign scope, author-only access, two redacted command streams, explicit recovery and one isolated PostgreSQL ciphertext restore. Independent mailboxes, generic object stores and external inference are unsupported and outside the protection claim.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The current project owner and processing paths use the selected custody mode, including their derived data and snapshots. No external model or public storage path is enabled. The delivery takes effect on merge.
<!-- SECTION:FINAL_SUMMARY:END -->
