---
id: STORY-032.01
title: Define organization encryption coverage and recovery boundaries
status: Done
assignee: []
created_date: '2026-12-12T15:59:54Z'
updated_date: '2026-12-20T02:18:07Z'
labels:
  - enterprise
  - technical
dependencies: []
documentation:
  - docs/plans/story-022-security-max-qualification.md
  - docs/adr/0306-hive-iam-configuration-signature.md
  - https://docs.cloud.google.com/kms/docs/envelope-encryption
  - docs/contracts/organization-custody.md
parent_task_id: STORY-032
type: spike
ordinal: 68000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Map protected content and derivatives to owners and storage paths. Relate this work to STORY-022.01 and STORY-022.05 while keeping data keys separate from signer configuration and password protection.

**Covers:** [STORY-032](story-032%20-%20Choose-who-controls-encryption-when-I-create-an-organization.md), E1–E4. **Relative effort:** M.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-022.01](story-022.01%20-%20Inventory-cryptographic-use-and-freeze-the-SECURITY-MAX-evidence-envelope.md), [STORY-022.05](story-022.05%20-%20Qualify-the-SECURITY-MAX-TLS-encryption-and-key-custody-profiles.md)

References: [Cryptographic qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md) · [Separate organization signing contract](../../../../../../docs/adr/0306-hive-iam-configuration-signature.md) · [Envelope encryption example](https://docs.cloud.google.com/kms/docs/envelope-encryption)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Produce a versioned coverage matrix including private content, historical versions, indexes, embeddings, AI results, backups and restoration paths. Name the minimum administrative fields that must remain available during an outage.
- [x] #2 E2 - Compare encryption approaches including envelope encryption. Document isolation, authorized plaintext processing, provider compatibility, data residency, latency, request cost and operational recovery. Record unsupported cases before choosing an architecture.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: no separate run for the coverage inventory. Mandatory deployed qualification of creation, custody, use, rotation and recovery belongs to STORY-032.02, STORY-032.03 and STORY-033–035.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Version 1 maps live writers, history, queues, derivatives and backups to their owners. It defines recovery-only metadata, unsupported storage paths, residency and cost constraints, and the per-write envelope and scoped Transit candidate. Provider and runtime qualification remain separate delivery items.
<!-- SECTION:FINAL_SUMMARY:END -->
