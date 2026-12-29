---
title: Product stories
category: navigation
tags: [wiki, index]
sources:
  - projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230.md
  - projects/aiforall/product-evidence/enterprise-access-and-protection.md
  - docs/guides/product-story-workflow.md
  - projects/aiforall/product-evidence/web-signup-account-delivery.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
summary: >-
  Find canonical oodhive stories and the evidence for account setup, account lifecycle and erasure, enterprise sign-in, directory access and organization encryption.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
updated: 2026-12-30
---

# Product stories

oodhive's approved public product stories live in `product-backlog/tasks/`
next to this note. They are the original Backlog.md files, not copies.

- Find a story by its `STORY-…` ID in the vault or QMD's `aiforall-wiki`
  collection. Use `backlog task list --plain` and `backlog task view <id> --plain`
  from the repository root to see the current board and file path.
- Read the stories here; edit them only through Backlog.md. Reconciliation
  reports can be found by the same story ID in `product-evidence/`. They describe
  observed behavior, not the agreed intent.
- Workshop interview notes are private and are not kept in the vault.

## Delivery evidence

- [[projects/aiforall/references/account-lifecycle-and-k6-diagnostics-20261230|STORY-015..019 account lifecycle, responsibilities & content erasure (PR #201)]] — ADR 0425 cross-service delivery, RLS/GDPR outbox hardening, 3-theme MUI Web UI, and 7-shard Kind k6 qualification.
- [[projects/aiforall/product-evidence/enterprise-access-and-protection|STORY-023 enterprise access and protection]] — Directory identity, browser SSO, current grants, key custody and recovery.
- [[projects/aiforall/product-evidence/web-signup-account-delivery|Web signup and account settings]] — PR #97, covering STORY-001, STORY-005, STORY-006, and STORY-012.
- [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 provisioning core]] — PR #144 supplied the early implementation. Its [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine agent contributions]] precede the deployed synchronization evidence.

[Product story workflow and local setup](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/guides/product-story-workflow.md)
