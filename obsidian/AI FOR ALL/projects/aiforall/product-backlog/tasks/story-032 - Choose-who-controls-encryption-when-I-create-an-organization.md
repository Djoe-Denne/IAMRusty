---
id: STORY-032
title: Choose who controls encryption when I create an organization
status: Done
assignee: []
created_date: '2026-12-12T15:59:32Z'
updated_date: '2026-12-21T06:28:17Z'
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
  - docs/adr/0306-hive-iam-configuration-signature.md
ordinal: 53000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As an organization creator, I want to choose a shared platform-managed key, a dedicated platform-managed key or a key in my enterprise's external key management service (KMS) before storing private content.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-022](story-022%20-%20Modernize-and-enforce-oodhive-cryptography.md)
- Technical work: [STORY-032.01](story-032.01%20-%20Define-organization-encryption-coverage-and-recovery-boundaries.md), [STORY-032.02](story-032.02%20-%20Apply-the-selected-encryption-mode-during-organization-creation.md), [STORY-032.03](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md)

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md) · [Separate organization signing contract](../../../../../../docs/adr/0306-hive-iam-configuration-signature.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Before confirmation I see who controls the key, what is covered, what remains available for recovery and the consequences of losing key access. I can identify the selected mode afterwards.
- [x] #2 E2 - Private project content, messages, attachments, drafts, history, indexes, embeddings, AI results and their backups follow the selected protection boundary. Personal accounts and unrelated organizations are outside it.
- [x] #3 E3 - The selected mode must be ready before protected data can be stored. If configuration fails, I can correct it; oodhive does not silently select another mode.
- [x] #4 E4 - Authorized services may use plaintext for permitted processing, including search and AI. This is not a promise of client-only encryption or authorization to share content with a third party.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery in progress: explicit creation intent and provider-gated first write. Qualification gates are recorded on STORY-032.01 through STORY-032.03.

E1 and E3: the Web scenarios and [auth-organization-custody](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) exercised selection, effective mode, pending setup, refusal and explicit activation. No fallback key was selected. E2 and E4 have actual project and search evidence plus a generic encrypted-record test; the absent independent backends remain outside the verified boundary. See docs/contracts/organization-custody.md and STORY-032.03.

Latest accepted [custody run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) on ad0a25c9: effective modes, readiness and real encrypted project content verified. No external inference, vector or messaging integration was added by this evidence.

2026-12-20: The owner approved the synthetic creation and administration views. The [deployed custody campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565) passed all 71 organization checks on merge c36ea9a9. Independent messaging, attachments, vector and AI integrations remain outside the verified scope of E2 and E4.

PR #162: Backend k6 E2E: required. E2/E4: The project content API and local processing now use the selected organization key. The creation confirmation explains the limits. Native project, storage and provider checks passed. A changed-screen review and deployed candidate evidence are still required.

PR #162, E2/E4. Backend k6 E2E: required. [Run 50702147225](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50702147225) verified private project data and authorized local processing under shared, dedicated and enterprise modes. The operator refused the enterprise provider after job submission. Both platform organizations continued to work; the enterprise job resumed only after successful restoration. Storage, application snapshots and a separate isolated ciphertext restore passed. The Web confirmation clarifies that search and local summarization use one message. All six regenerated synthetic views passed design review. The revised creation screen still needs owner feedback or a waiver before finalizing this story.

2026-12-21: The owner explicitly approved the revised organization creation confirmation in the six Chromium captures for Carnet commun, Forge ouverte and Agora at 360 and 1280 pixels. Accounts and provider responses were synthetic. This resolves the pending visual review. [CI 50706759747](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50706759747) passed all 122 Playwright journeys. [Hosted k6 50708453388](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50708453388) passed 682 checks and 755 HTTP requests on merge 794a9a87, including 128 organization custody checks across the three modes and an isolated physical restore.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
All four criteria are verified for the supported organization project, backup and local processing paths. Owner approval covers the revised confirmation. The status takes effect when PR #162 merges.
<!-- SECTION:FINAL_SUMMARY:END -->
