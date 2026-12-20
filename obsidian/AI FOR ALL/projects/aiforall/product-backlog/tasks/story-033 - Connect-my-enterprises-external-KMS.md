---
id: STORY-033
title: Connect my enterprise's external KMS
status: Done
assignee: []
created_date: '2026-12-12T15:59:32Z'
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
  - https://docs.cloud.google.com/kms/docs/ekm
ordinal: 54000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
As the authorized key administrator, I want to connect my organization's key while keeping the master key under enterprise control.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Technical work: [STORY-033.01](story-033.01%20-%20Qualify-an-organization-scoped-external-KMS-connection.md)

References: [Organization data protection](../../../../../../docs/contracts/organization-custody.md) · [External key custody example](https://docs.cloud.google.com/kms/docs/ekm)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - I can identify the intended key by reference and verify the connection for this organization without uploading the master key to oodhive.
- [x] #2 E2 - An invalid, inaccessible or wrongly scoped key cannot be activated. A failed test leaves any working binding intact and explains what needs attention without exposing credentials.
- [x] #3 E3 - I can see which binding is active and its last verification outcome. An administrator of another organization cannot use or change it.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Provider choice and boundaries: see docs/contracts/organization-custody.md and STORY-033.01. No binding may become ready from configuration alone.

E1–E3: [auth-organization-custody](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) exercised setup by reference, wrong-scope refusal, foreign administrator denial, failed replacement with an active key and a dated, redacted audit. Credentials and provider endpoints are operator inputs only. The Web preview used synthetic data. Final revision and visual review remain open.

Provider-backed controls and the final revision check passed on [ad0a25c9](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599). The user-facing connection and status views await visual acceptance.

2026-12-20: The owner approved the connection and status views with simulated credentials and responses. The [hosted campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50633740565) separately verified the real OpenBao 2.6.2 provider, failed replacement, organization scope and redacted results on merge c36ea9a9.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
An administrator selects a scoped reference, verifies the connection and sees its status. A failed replacement leaves the active binding intact. Provider credentials remain with the operator.
<!-- SECTION:FINAL_SUMMARY:END -->
