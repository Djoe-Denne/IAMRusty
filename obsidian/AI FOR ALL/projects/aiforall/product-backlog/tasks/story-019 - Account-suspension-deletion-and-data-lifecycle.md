---
id: STORY-019
title: Account suspension, deletion, and data lifecycle
status: Done
assignee: []
created_date: '2026-11-22T13:58:29Z'
updated_date: '2026-12-29T23:03:01Z'
labels:
  - epic
dependencies: []
documentation:
  - docs/guides/product-story-workflow.md
ordinal: 19000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
## Purpose

Keep account suspension, reactivation, and deletion coherent across oodhive services. Each affected service must account for the data, rights, and community entities it owns or projects. Suspension is reversible and distinct from definitive deletion.

## Linked stories

- [STORY-015: Resolve community responsibilities before deletion](story-015%20-%20Resolve-my-community-responsibilities-before-deleting-my-account.md). Production prerequisite for deletion: indispensable responsibilities are effectively covered or the entity is archived before the account becomes inaccessible.
- [STORY-016: Handle messages and contributions](story-016%20-%20Handle-my-messages-and-contributions-on-account-deletion.md). Defines what is erased or retained on definitive deletion, not while deletion is pending or the account is suspended.
- [STORY-017: Plan responsibilities across organizations and projects](story-017%20-%20Plan-my-responsibilities-across-organizations-and-projects.md). Covers the choices and dependencies the person sees before suspension or deletion; complements STORY-015.
- [STORY-018: Choose which projects to reopen](story-018%20-%20Choose-which-projects-to-reopen-after-unarchiving-an-organization.md). Covers explicit project reopening after organization unarchival, not account reactivation.

## Ongoing scope

Keep this epic open as services are added. For each new service, review suspension, reactivation, pending deletion, cancellation, and definitive erasure of account-linked data and rights. Record an explicit no-impact decision where applicable. Each release has its own bounded service scope and verifiable outcomes; finishing these stories does not close the epic.

This entry groups product intent; it does not approve an end-to-end release. The IAM suspension and deletion journeys still need reconciliation, and support monitoring belongs to a separate operations follow-up.
<!-- SECTION:DESCRIPTION:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Per-service lifecycle coverage matrix updated for branch feat/account-lifecycle-stories-015-019 (ADR 0425): IAMRusty (suspension, 30-day pending_deletion, isolated follow-up token + password/6-digit code+TOTP, idempotent due erasure sweep), Hive (org responsibilities, 14-day owner/admin succession transfers, org archival cascade to Manifesto, unarchive without auto-reopening projects, custody purge & member/transfer erasure), Manifesto (project responsibilities, org-inheritance coverage, bulk/single succession transfers, org-archive cascade, selective/bulk eligible unarchive + public step-up, STORY-016 contributions/attachments erasure & two-phase custody purge), Telegraph (challenge-code envelope decryption, succession invite email+in-app dedupe, tenant-isolated notification erasure), sentinel-sync (chunked <=50-tuple OpenFGA projections for org/project archive, unarchive, succession accept, member removal), Web (3-theme MUI AccountLifecyclePanel, OrganizationLifecyclePanel, ProjectContributionsPanel, AccountLifecycleFollowUpPage). Epic remains open (Accepted intent) for future services.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Delivered in PR #201 (e1178085, ADR 0425): end-to-end account lifecycle state machine (active, suspended, pending_deletion, erased), immediate session cutoff, sessionless reactivation and pending-deletion follow-up via X-Account-Followup-Token (no browser session cookie), 6-digit email challenge for passwordless accounts, and due-erasure sweep. Verified by Rust unit/IT suites, Playwright, k6 Kind, and 71/71 CI checks.
<!-- SECTION:FINAL_SUMMARY:END -->
