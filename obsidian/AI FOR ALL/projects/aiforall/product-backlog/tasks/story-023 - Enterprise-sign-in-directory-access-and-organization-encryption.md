---
id: STORY-023
title: Enterprise sign-in, directory access and organization encryption
status: Done
assignee: []
created_date: '2026-12-12T15:59:17Z'
updated_date: '2026-12-21T10:45:23Z'
labels:
  - enterprise
  - epic
dependencies: []
documentation:
  - docs/adr/0305-account-identity-trust-domain.md
  - docs/adr/0314-principal-authority-through-openfga.md
  - docs/contracts/organization-custody.md
  - docs/contracts/enterprise-delivery.md
  - >-
    obsidian/AI FOR
    ALL/projects/aiforall/product-evidence/enterprise-access-and-protection.md
ordinal: 44000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
An organization can use its own identity systems, control access as its workforce changes and choose who controls encryption of its private content. A person can work with several organizations without one employer taking over the person's account. oodhive owns the sign-in journey and policy decisions. No third-party identity server is required as an additional platform dependency.

Sign-in, provisioning, authorization and data encryption are separate decisions. The encryption choice concerns stored content and its derivatives, not identity signing or client-only encryption. The scope covers new organizations. Migration between encryption modes, directory write-back, account merging, provider-initiated SAML sign-in and global provider logout are separate work. Specific vendors, deployment topology and service boundaries remain open.

## Business stories

- [STORY-024 — Configure work sign-in for my organization](story-024%20-%20Configure-work-sign-in-for-my-organization.md)
- [STORY-025 — Sign in with my Active Directory or LDAP account](story-025%20-%20Sign-in-with-my-Active-Directory-or-LDAP-account.md)
- [STORY-026 — Sign in through my organization's SAML provider](story-026%20-%20Sign-in-through-my-organizations-SAML-provider.md)
- [STORY-027 — Sign in through my organization's OpenID Connect provider](story-027%20-%20Sign-in-through-my-organizations-OpenID-Connect-provider.md)
- [STORY-028 — Reuse my managed work session for sign-in](story-028%20-%20Reuse-my-managed-work-session-for-sign-in.md)
- [STORY-029 — Synchronize users, groups and memberships from my enterprise](story-029%20-%20Synchronize-users-groups-and-memberships-from-my-enterprise.md)
- [STORY-030 — Assign organization and project access through explicit group rules](story-030%20-%20Assign-organization-and-project-access-through-explicit-group-rules.md)
- [STORY-031 — Stop a departing employee's access to my organization](story-031%20-%20Stop-a-departing-employees-access-to-my-organization.md)
- [STORY-032 — Choose who controls encryption when I create an organization](story-032%20-%20Choose-who-controls-encryption-when-I-create-an-organization.md)
- [STORY-033 — Connect my enterprise's external KMS](story-033%20-%20Connect-my-enterprises-external-KMS.md)
- [STORY-034 — Rotate an organization key without losing protected content](story-034%20-%20Rotate-an-organization-key-without-losing-protected-content.md)
- [STORY-035 — Revoke or restore access to protected organization content](story-035%20-%20Revoke-or-restore-access-to-protected-organization-content.md)

## Technical stories

- [STORY-024.01 — Decide the enterprise sign-in boundary owned by oodhive](story-024.01%20-%20Decide-the-enterprise-sign-in-boundary-owned-by-oodhive.md)
- [STORY-024.02 — Manage organization connections and explicit account links](story-024.02%20-%20Manage-organization-connections-and-explicit-account-links.md)
- [STORY-025.01 — Integrate Active Directory and LDAP sign-in](story-025.01%20-%20Integrate-Active-Directory-and-LDAP-sign-in.md)
- [STORY-026.01 — Integrate oodhive-initiated SAML 2.0 browser sign-in](story-026.01%20-%20Integrate-oodhive-initiated-SAML-2.0-browser-sign-in.md)
- [STORY-027.01 — Bind enterprise OIDC sign-in to the organization connection](story-027.01%20-%20Bind-enterprise-OIDC-sign-in-to-the-organization-connection.md)
- [STORY-028.01 — Support managed browser SSO and its interactive fallback](story-028.01%20-%20Support-managed-browser-SSO-and-its-interactive-fallback.md)
- [STORY-029.01 — Define the source of truth for enterprise identities and memberships](story-029.01%20-%20Define-the-source-of-truth-for-enterprise-identities-and-memberships.md)
- [STORY-029.02 — Reconcile read-only LDAP and AD directory snapshots](story-029.02%20-%20Reconcile-read-only-LDAP-and-AD-directory-snapshots.md)
- [STORY-029.03 — Receive SCIM 2.0 user and group provisioning](story-029.03%20-%20Receive-SCIM-2.0-user-and-group-provisioning.md)
- [STORY-030.01 — Attribute effective access to explicit group mappings](story-030.01%20-%20Attribute-effective-access-to-explicit-group-mappings.md)
- [STORY-031.01 — Enforce organization deactivation across active sessions](story-031.01%20-%20Enforce-organization-deactivation-across-active-sessions.md)
- [STORY-032.01 — Define organization encryption coverage and recovery boundaries](story-032.01%20-%20Define-organization-encryption-coverage-and-recovery-boundaries.md)
- [STORY-032.02 — Apply the selected encryption mode during organization creation](story-032.02%20-%20Apply-the-selected-encryption-mode-during-organization-creation.md)
- [STORY-033.01 — Qualify an organization-scoped external KMS connection](story-033.01%20-%20Qualify-an-organization-scoped-external-KMS-connection.md)
- [STORY-032.03 — Protect stored content and derived data under the selected mode](story-032.03%20-%20Protect-stored-content-and-derived-data-under-the-selected-mode.md)
- [STORY-034.01 — Rotate key versions and prove backup recovery](story-034.01%20-%20Rotate-key-versions-and-prove-backup-recovery.md)
- [STORY-035.01 — Enforce immediate KMS withdrawal and verified restoration](story-035.01%20-%20Enforce-immediate-KMS-withdrawal-and-verified-restoration.md)

References: [Account and trust domains](../../../../../../docs/adr/0305-account-identity-trust-domain.md) · [Principal and permissions](../../../../../../docs/adr/0314-principal-authority-through-openfga.md) · [Organization data protection](../../../../../../docs/contracts/organization-custody.md)
<!-- SECTION:DESCRIPTION:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Delivery baseline 17a686b8. Backend k6 E2E: required for all browser examples. The coordinated work registration uses the existing gateway and IAM checks. Qualification requires independent providers; managed Windows requires a separate authorized device.

Enterprise browser access: [CI 50587546628](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50587546628) and [hosted k6 50588054831](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588054831), attempt 1, ec648a51 + 37a5ea7f tested as 7ccaa3e5. All 16 cases, 388 named checks and 345 expected HTTP requests passed. This includes both federated logouts, recovery cutoff, the Chromium sandbox and writer checks. SAN restoration, package and campaign cleanup passed. The new browser interruption checks, directory and key custody extensions require their own current verdicts. The Microsoft and independent content integration limits remain open.

Directory deployment: [hosted k6 50588477527](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50588477527), attempt 1, e68fbe79 + 37a5ea7f tested as afea7257. All 16 cases, 463 checks and 450 HTTP requests passed. The writer reported three managed sources, two confirmed targets, 15 SCIM changes, two sealed publications, three withdrawals, one recovery and zero open work sessions. Sandbox, SAN restoration, package and campaign cleanup passed. CI 50587546551 separately failed the OAuth cleanup observer; the next revision isolates that actor. The Microsoft profiles, additional interruption tests and organization protection require their own evidence.

PR #153 merged as 4188f1ff. Tree 20ec16f94a10689a2dfbedac80441d5f1e443f36 is identical to the accepted head 683df573. [CI 50594163513](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594163513) and [hosted k6 50594649028](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50594649028) passed: 16 cases, 392 named checks, 345 requests, final writer correlation, SAN restoration and clean release. The earlier failed retention check is retained separately. This establishes STORY-026 and STORY-027, without extending the result to managed Windows.

The [directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50595470325) executed the exact 4efd136c candidate on 37a5ea7f as 65d896b0: 16 cases, 470 checks and 457 requests, writer correlation, SAN restoration and both cleanups passed. The separate freshness job failed when #153 merged. These are historical observations; a fresh campaign must validate the current PR merge.

The [fresh directory campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50599380728) passed both jobs (16 cases, 470 checks, 457 requests) using producer 50598763468. The merged federation result also passed its independent [master push CI and full k6 run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50597131122) on 4188f1ff. No Microsoft or visual acceptance is inferred.

The [combined campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) accepted all 17 cases, 524 checks and 563 requests on c64cb746 (922677ca with base 37a5ea7f). It confirmed the directory and custody writer effects, including two interrupted SAML flows and no outstanding payloads. Both cleanups and SAN restoration passed. The separate final revision check failed when #153 advanced master. Repeat against the new merge; this result does not qualify Microsoft, hardware custody, separate AI or messaging services.

The [updated custody campaign](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) passed both jobs on ad0a25c9 (f09c7501 with base 4188f1ff; CI producer 50599394373 attempt 1). Confirmed 17/17 cases, 524/524 named checks, 563 requests, 52 custody controls, the three browser sandbox observations, exact directory and custody writer effects, certificate restoration and independent cleanup. Prior failed attempts remain recorded separately.

2026-12-20: The owner approved both Chromium galleries: eight directory states and twenty organization protection states, across three appearances at 360 and 1280 pixels. The accounts, directories and provider responses in these previews were synthetic. This supersedes earlier pending visual review notes. The [combined functional run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50640209605) separately passed 557 checks on merge 8bbbcea2. Microsoft AD DS, managed Windows sign-in and independent data services remain outstanding.

PR #162: Backend k6 E2E: required. One coordinated PR covers the five remaining business stories and four technical tasks. Initial CI 50680019364 failed the first Linux AD sign-in test. Hosted execution 50681436171 verified the five earlier shards (557 checks) and cleanup, but the new AD shard failed at startup. The profile now uses an explicit people OU and leaves socket closure to the client. A separate Microsoft domain controller and managed Windows device remain prerequisites for full acceptance.

PR #162. Backend k6 E2E: required. [Run 50702147225](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50702147225) verified merge 3dfa82b5, head 03edda08, base 15b088b7, using the five successful producers from 50700271533 attempt 1. Six independent Kind shards passed 18 scenarios, 682 checks and 755 HTTP requests. All packaging and campaign cleanups, SAN restoration, report and final revision verification passed. AD-shaped LDAPS and automatic Dex controls confirmed three tested authorities, two explicit employee links, zero open sessions for both actors, two sealed publications and one withdrawal. Shared and dedicated processing remained available during enterprise refusal. The separate CI gate failed before Playwright shard 4 on a vendor package feed; the previous unchanged Web tree passed 122/122 across four shards. STORY-032.03 and STORY-035 are staged Done for merge. Eight of twelve business stories and fourteen of seventeen technical tasks are Done in this PR. Keep STORY-032 open pending review of the revised confirmation. STORY-025, 028 and 029 require the authorized Microsoft runs documented in docs/guides/enterprise-setup.md. The epic remains In Progress.

2026-12-21: The owner approved all six revised organization confirmation views and requested that PR #162 remain open until Microsoft qualification. STORY-032 joins STORY-032.03 and STORY-035 as Done on merge. The PR now covers 9/12 business stories and 14/17 technical tasks. [CI 50706759747](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50706759747) and [k6 50708453388](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50708453388) passed on head 4c1b69bb, merge 794a9a87, including 122 Playwright journeys, 682 k6 checks and cleanup on all six shards. Remaining: STORY-025 / 025.01 and STORY-029 / 029.02 require an authorized isolated Microsoft domain controller. STORY-028 / 028.01 requires a managed Windows 11 device, Edge work profile, Entra tenant and interactive control. The synthetic protocol evidence remains separate. Resume in the same PR using docs/guides/enterprise-setup.md.

Owner decision 2026-12-21: qualify the remaining directory and managed browser examples against an isolated Samba AD domain. This replaces the previous Microsoft lab prerequisite. Keep all access, identity, fallback and read-only synchronization checks. Vendor-specific certification remains outside this scope.

Backend k6 E2E: required and passed. [CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933) and [deployed k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391), attempt 1, verified PR #163 head 7fa2b2d1 on base 91d9397c as 9a8a267b. All 12 business stories and 17 technical tasks are delivered within the approved scope. 18 scenarios, 690 named checks and 757 k6 HTTP requests passed across six shards, including certificate restoration and twelve cleanup receipts. Playwright passed 123 distinct journeys across four shards. Microsoft-specific certification remains outside the Samba AD scope.
<!-- SECTION:NOTES:END -->
