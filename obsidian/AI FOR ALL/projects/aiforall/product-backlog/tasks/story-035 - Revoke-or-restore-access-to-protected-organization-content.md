---
id: STORY-035
title: Revoke or restore access to protected organization content
status: In Progress
assignee: []
created_date: '2026-12-12T15:59:33Z'
updated_date: '2026-12-20T21:48:22Z'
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
  - https://docs.cloud.google.com/kms/docs/ekm
ordinal: 56000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an enterprise key administrator, I want withdrawal of KMS permission to stop new uses immediately and restoration to require a working authorization.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Technical work: [STORY-035.01](story-035.01%20-%20Enforce-immediate-KMS-withdrawal-and-verified-restoration.md)

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md) · [External key custody example](https://docs.cloud.google.com/kms/docs/ekm)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Every new protected read, write, search, backup restoration or AI operation needs current KMS authorization. Revocation, refusal or unavailability blocks new use without a grace period, even with cached material or an open session.
- [x] #2 E2 - A queued job must satisfy the same rule when it starts. No plaintext fallback, alternative platform key or unprotected copy is used. Already disclosed content cannot be recalled.
- [x] #3 E3 - Only the minimal administration and recovery information needed to diagnose and restore key access remains available. Other organizations and personal accounts remain usable.
- [x] #4 E4 - After access is restored and positively verified, authorized operations can resume. I can review the time, scope and outcome of connection, rotation, withdrawal and restoration events without seeing private content or key material.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Withdrawal and recovery qualification tracked in STORY-035.01. No reusable authorization or data key and no automatic reopening after a refusal.

E2–E4: the [hosted case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) exercised provider withdrawal between scheduling and execution, no fallback, recovery-only administration, independent availability and positively verified resumption. E1 was demonstrated on deployed project reads, writes, search and restore, and synthetic records only for AI. Independent AI processing remains unverified. Updated merge and visual review remain open.

Freshness correction: [50600215599](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) passed the hosted run and final revision check. The real provider, project and application backup checks do not prove a separate AI integration. The rendered administration interface also awaits visual acceptance.

2026-12-20: The owner approved the withdrawal, refusal and recovery views in the synthetic gallery. The [deployed provider campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565) confirmed immediate denial, deferred verification and explicit recovery. Independent AI processing remains unverified for E1.

PR #162: Backend k6 E2E: required. E1: Each new project operation including execution of a previously prepared summary rechecks access and the current key. Integration tests exercise denial on a warm session. The hosted provider refusal and positive revalidation must be checked on the current revision.
<!-- SECTION:NOTES:END -->
