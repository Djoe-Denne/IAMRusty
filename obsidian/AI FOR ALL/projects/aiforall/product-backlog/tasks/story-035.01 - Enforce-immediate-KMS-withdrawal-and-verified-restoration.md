---
id: STORY-035.01
title: Enforce immediate KMS withdrawal and verified restoration
status: Done
assignee: []
created_date: '2026-12-12T15:59:55Z'
updated_date: '2026-12-20T08:40:21Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.03
documentation:
  - docs/plans/story-022-security-max-qualification.md
  - https://docs.cloud.google.com/kms/docs/ekm
parent_task_id: STORY-035
type: task
ordinal: 73000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define admission for every new protected operation, including background jobs. Qualify how an external provider can enforce current authorization before advertising support.

**Covers:** [STORY-035](story-035%20-%20Revoke-or-restore-access-to-protected-organization-content.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-022.06](story-022.06%20-%20Exercise-profile-retirement-and-cryptographic-failure-containment.md)
- Depends on: [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md)

References: [Cryptographic qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md) · [External key custody example](https://docs.cloud.google.com/kms/docs/ekm)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Prove that refusal, revocation or loss of the KMS stops each new protected use, including a queued job starting after withdrawal. Cached data or key material cannot substitute for current authorization.
- [x] #2 E2 - Verify recovery-only administration, independent organization availability, explicit positive revalidation and redacted audit evidence. Measure per-operation cost and latency without introducing a grace period.
- [x] #3 E3 - Document the boundary for work already admitted and information already disclosed. A provider whose guarantees cannot meet the cutoff remains unqualified.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E3). Exercise current provider refusal, queued use, recovery-only availability, tenant isolation, and explicit verification with cost and timing evidence.

The [deployed custody case](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) denied new project operations and a deferred backup check after withdrawal. It observed refusal after positive use, recovery-only administration, independent organization and personal availability, no automatic reopening, positive revalidation and a redacted audit. Native OpenBao also stopped after a warm read. The published boundary covers each new admission and cannot recall previously delivered plaintext. The latency, per-operation request cost and limits are in docs/contracts/organization-custody.md. This covers the actual application paths and the storage primitive; there is no separate AI service or production scheduler qualification.

Confirmed by [50600215599](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) on ad0a25c9. The queued backup check was refused after key withdrawal and succeeded only after a fresh positive revalidation. Both independent availability controls and the final revision check passed.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Provider refusal stops new uses at the real project and application-snapshot boundaries. Recovery requires an explicit positive check. No running work or previously disclosed plaintext is claimed to be recalled. Separate application integrations remain scoped under STORY-032.03.
<!-- SECTION:FINAL_SUMMARY:END -->
