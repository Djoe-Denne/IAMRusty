---
id: STORY-029.02
title: Reconcile read-only LDAP and AD directory snapshots
status: Done
assignee: []
created_date: '2026-12-12T15:59:52Z'
updated_date: '2026-12-21T10:45:22Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-029.01
documentation:
  - https://www.rfc-editor.org/info/rfc4511/
  - https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties
  - docs/contracts/controlled-directory-provisioning.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
parent_task_id: STORY-029
type: task
ordinal: 64000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Read users, groups and memberships over an approved private connection. Specify supported directory variants and the limits of nested membership handling.

**Covers:** [STORY-029](story-029%20-%20Synchronize-users-groups-and-memberships-from-my-enterprise.md), E1–E4. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Depends on: [STORY-029.01](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md)

References: [LDAP](https://www.rfc-editor.org/info/rfc4511/) · [Active Directory identifiers](https://learn.microsoft.com/en-us/windows/win32/ad/naming-properties)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 E1 - Verify initial and subsequent imports, renames, membership changes and explicit deactivation with representative LDAP and AD fixtures. Confirm no writes to the source directory.
- [x] #2 E2 - Exercise partial reads, interruption and resumption. Only a complete authoritative snapshot can establish removal by absence. Report incomplete progress separately from success.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required for E1/E2. The deployed WorkConnect path must prove authoritative, read-only directory snapshots and distinguish incomplete results from published changes. PR #142 is interactive OpenLDAP evidence only; Microsoft AD DS qualification remains unavailable. No acceptance criterion is claimed by this preflight.

Draft validation: Windows-native unit and PostgreSQL tests exercise the recovered reducer and writer. A real, isolated OpenLDAP test verifies a paginated sealed export against an independent manifest and rejects a successful ACL-filtered view. The LDAP transport requires bounds before decoding, and production enrollment, reporting, outbox delivery, deployed k6, and Microsoft AD DS qualification are outstanding. E1 and E2 remain unchecked.

The sealed OpenLDAP reader now has bounded predecode framing and a passing native protocol run. The dormant IAM S01 gate passed 20 native writer tests, including the close-versus-draft race and denial of Test OAuth state creation after closure. There is still no production enrollment handshake, deployed run reporting, outbox delivery, provisioning k6 result, or Microsoft AD DS snapshot qualification.

Hive writer checkpoint: all 25 native organization API cases passed. The reservation, exact acknowledgement and internal recovery preserve Pending, and deletion of a pending organization has a redacted 409 with unchanged writer state. The preceding dd3451c3 draft passed required CI and CodeQL with 95.6% Sonar new-code coverage on changed Rust. Private Hive-to-IAM transport, active WorkConnect enrollment and reporting, broker delivery, deployed k6, and the Microsoft qualification remain outstanding.

Run processor checkpoint: the internal WorkConnect processor passed 9 native protocol cases and 73 unit cases; it refuses raw LDAP writer input, stale attempts and stale reports. The hosted k6 campaign on the previous head failed one interactive sign-in check (auth-work-ldap revoked-mfa-no-session). The product path for that check is unchanged from PR #142 and is covered by passing native tests; the campaign does not publish which part of the check failed, so the scenario now records a bounded observation for the next campaign. No provisioning k6 scenario, broker delivery, deployed administration or Microsoft qualification exists yet.

Qualification update: head ef1aa49e aligns the story branch with master d7cc708; test merge 63045f1c has the required parents. Producer CI 50476495341/1 passed all 60 jobs, and CodeQL Rust/automation passed. Hosted campaign 50476954224/1 and its independent revision verification passed on merge 63045f1c using producer 50476495341/1. All 16 cases completed; auth-work-ldap passed 108/108 checks in one iteration and 21 requests, including cancel-* and revoked-mfa-no-session. SAN restoration, sandbox/renderer observation and cleanup passed with zero owned running resources. Diagnostic commit ff0176cf adds a bounded refusal receipt without changing the oracle; 26 campaign and 10 scenario-contract tests passed locally. Earlier functional failures did not reproduce, and no failure receipt is published on a successful case, so no product root cause is claimed. The earlier 50476017617 admission failure was PR_E2E_MERGE_IDENTITY from a stale base and was fixed by the ef1aa49e alignment. PR #144 remains draft and unmerged. Activation, broker delivery, deployed provisioning k6 and Microsoft AD DS qualification remain outstanding; acceptance criteria are unchanged and unchecked.

Delivery waiver: the user explicitly requested pushing this backlog update and merging PR #144 without waiting for a new check. The successful hosted campaign applies to head ef1aa49e and test merge 63045f1c, not to the new backlog-commit head. No admin bypass is authorized by this note.

The sealed export reader now has a separate AD DS path for binary identity, explicit account status, member range continuation and primary group resolution. Representative BER fixtures are not a Microsoft qualification. See docs/contracts/controlled-directory-provisioning.md. Backend k6 E2E: required for E1–E2.

2026-12-20 representative AD export: five native work-connect-infra AD tests passed, including interrupted read, restart at the original seal, same-GUID rename and explicit deactivation, removal of a direct membership, retained primary group, prior target and operation-tag checks. The LDAPS service is scripted. It does not qualify a Microsoft domain controller. See docs/contracts/controlled-directory-provisioning.md. The deployed OpenLDAP gate is tracked separately.

E2: auth-work-ldap on [65d896b0](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325) temporarily removed the second sealed endpoint. The incomplete report preserved the published revision and group, showed zero withdrawals and retained prior access. The next complete pull after restoration established revision 2 and one effective withdrawal. The independent AD DS reader simulation also exercises resume from the identical seal. Actual Microsoft AD DS remains unqualified for E1. The hosted job's final base check requires a fresh run.

Freshness correction: [50599380728](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728) passed both jobs on c8708cc0. The interrupted second sealed read retained the old revision, group and access until a complete read. E1 remains open for an authorized Microsoft AD DS fixture.

PR #162: Backend k6 E2E: required. E1–E2: The native client follows the sealed LDAPS projection through a disconnect and an explicit same-GUID rename and deactivation. Direct membership disappears and the primary group remains. No writes are accepted by the fixture. The real Microsoft deployment remains Unverified.

PR #162, E1/E2. Backend k6 E2E: required. [Run 50698191666](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50698191666) passed two sealed publications, an interrupted second read, retention of the prior grant and exactly one withdrawal after resumption in auth-work-ad-contract. Read-only synthetic AD responses include a stable GUID, renamed person, group change, primary group and explicit deactivation. The independent OpenLDAP and SCIM campaign passed. A live Microsoft AD DS export and directory audit remain required for E1; see docs/guides/enterprise-setup.md.

Owner decision 2026-12-21: use Samba AD as the AD authority for E1. Keep the independent seal, effective grants and withdrawal checks, read-only access and incomplete-run guarantees. Microsoft certification is outside this qualification. Backend k6 E2E: required for E1–E2.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. E1: Two complete read-only Samba AD imports used an independent seal and a distinct export reader. The controller audit and scoped revisions checked source stability. Rename preserved identity, direct membership changed, the primary group remained and explicit inactivity withdrew access. The interrupted read preserved the previous revision. OpenLDAP remains an independent control.
<!-- SECTION:NOTES:END -->
