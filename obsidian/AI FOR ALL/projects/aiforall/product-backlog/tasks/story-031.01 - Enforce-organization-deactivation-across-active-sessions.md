---
id: STORY-031.01
title: Enforce organization deactivation across active sessions
status: Done
assignee: []
created_date: '2026-12-12T15:59:53Z'
updated_date: '2026-12-20T08:29:58Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.02
  - STORY-029.03
  - STORY-030.01
documentation:
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/adr/0303-sentinel-sync-worker-fga.md
  - docs/adr/0417-browser-only-platform-user-access.md
  - docs/adr/0423-managed-directory-decisions.md
parent_task_id: STORY-031
type: task
ordinal: 67000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the effective cutoff and apply the organization-specific block across protected services. Keep the personal account and unrelated organizations independent.

**Covers:** [STORY-031](story-031%20-%20Stop-a-departing-employees-access-to-my-organization.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.02](story-029.02%20-%20Reconcile-read-only-LDAP-and-AD-directory-snapshots.md), [STORY-029.03](story-029.03%20-%20Receive-SCIM-2.0-user-and-group-provisioning.md), [STORY-030.01](story-030.01%20-%20Attribute-effective-access-to-explicit-group-mappings.md)

References: [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md) · [Access projections](../../../../../../docs/adr/0303-sentinel-sync-worker-fga.md) · [Browser access](../../../../../../docs/adr/0417-browser-only-platform-user-access.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Demonstrate that after confirmed deactivation neither a pre-existing sign-in nor a new sign-in can use protected organization resources, even with direct privileges or delayed projections.
- [x] #2 E2 - Verify the unaffected account and second organization, distinguish loss of group access from deactivation and prove that delayed updates do not reactivate the person.
- [x] #3 E3 - Qualify both directory and SCIM inputs before delivery. Record the distinction between received, pending and effective withdrawal; an unavailable downstream must not be reported as completed.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for current and new sessions, delayed projections, alternate login, SCIM, sealed pulls and denial at protected organization and project resources. Native IAM link and Hive peer tests are complementary.

Hive it-2fe438a9dd1b41bc81579600d86d3bea: 26/26 native tests. A cached allow and previous membership are denied after withdrawal and unlink; another organization remains available. A lost approval reply pins the original role until retirement acknowledges the writer outcome. Private peers are scripted. Manifesto project visibility tests: 7/7. Live multi-service checks remain open.

E1–E2: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527) confirmed denial for existing and alternate sessions, retained other-organization access, and distinguished the final group removal from a population block. Newer positive state alone did not reopen access. A fresh approved review was necessary. Hive's native cached-grant test adds the delayed projection control. E3 has both inputs and current withdrawal reports; an interrupted deployment check follows.

E3: [auth-work-ldap at 65d896b0](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325) confirmed both the sealed LDAP and SCIM paths. Report reception and a pending notification are separate from a live denial. The writer recorded three withdrawals and one recovery. After a successful effective report, the native Hive test required a 503 with an empty body while the downstream was unavailable and a new positive observation on recovery (organization_api_tests, it-762f0dfd7fdb48fd8bf32d0f1cb57819, 26/26). This strengthens the original cached-allow check. The final hosted freshness job must be repeated after the base change.

The [updated hosted run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728) passed the campaign and final revision check on c8708cc0. Head 6218c469, base 4188f1ff, producer 50598763468 attempt 1. Its writer confirmed 15 SCIM changes, two complete LDAP publications, three withdrawals, one independently approved recovery, and no open work sessions. All 470 checks, SAN restoration and both cleanup receipts passed.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Verified scoped deactivation for both LDAP and SCIM through the deployed browser path, including prior sessions, independent manual grants and other sign-in methods. Hive's native outage test prevents a cached report from claiming completion.
<!-- SECTION:FINAL_SUMMARY:END -->
