---
title: Product stories
category: navigation
tags: [wiki, index]
sources:
  - docs/guides/product-story-workflow.md
  - projects/aiforall/product-evidence/web-signup-account-delivery.md
  - projects/aiforall/references/session-workconnect-provisioning-20261219.md
  - projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219.md
summary: Find the canonical oodhive Backlog.md stories, their workflow, and delivery evidence that is tracked separately from approved intent.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
updated: 2026-12-19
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

- [[projects/aiforall/product-evidence/web-signup-account-delivery|Web signup and account settings]] — PR #97, covering STORY-001, STORY-005, STORY-006, and STORY-012.
- [[projects/aiforall/references/session-workconnect-provisioning-20261219|STORY-029.02 provisioning core]] — PR #144 merged dormant slices; acceptance criteria remain unchecked. See the [[projects/aiforall/references/session-workconnect-provisioning-agent-contributions-20261219|nine agent contributions]] and the exact native/k6/merge evidence boundaries.

[Product story workflow and local setup](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/guides/product-story-workflow.md)
