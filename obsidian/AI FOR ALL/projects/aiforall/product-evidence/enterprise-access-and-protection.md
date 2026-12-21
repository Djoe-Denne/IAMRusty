---
title: >-
  STORY-023: enterprise access and private project protection
category: references
tags: [iam, organizations, security, testing]
sources:
  - docs/contracts/enterprise-delivery.md
  - docs/contracts/work-connect.md
  - docs/contracts/controlled-directory-provisioning.md
  - docs/contracts/private-project-materials.md
  - docs/guides/enterprise-setup.md
  - docs/adr/0424-samba-ad-qualification.md
  - ops/tests/k6/ci/README.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/162
  - https://github.com/Djoe-Denne/IAMRusty/pull/163
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391
summary: >-
  What proves Samba AD identity, browser SSO, read-only imports, effective withdrawal and protection of messages and summaries, and which systems remain unverified.
provenance:
  extracted: 1.0
  inferred: 0.0
  ambiguous: 0.0
created: 2026-12-21
updated: 2026-12-21
---

# STORY-023: enterprise access and private project protection

Start with [[projects/aiforall/product-stories|the authoritative stories]].
The [delivery record](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/enterprise-delivery.md)
tracks the revisions behind these decisions. The owner selected an isolated
Samba AD domain on 2026-12-21. Microsoft AD DS, Windows, Edge and Entra
remain unverified.

## What makes a sign-in trustworthy?

**STORY-024–028.** An administrator tests and activates an approved connection
before managed enrollment. The person confirms a link or completes signup.
The connection, organization and provider subject identify the account.
Using the same login in another authority cannot transfer a link.

The [[projects/aiforall/concepts/enterprise-ldap-sign-in|directory and browser paths]]
establish different facts. A direct Samba login requires an enabled object,
a GUID bind, matching domain, account and authenticated SID, and an unchanged
second lookup. Integrated sign-in requires the provider to verify the
browser's service ticket. IAM still controls local factors and sessions.
SAML and native OIDC also have separate issuer and callback controls.

## When does access change?

**STORY-029–031.** The directory reader imports independently sealed
generations. The AD case combines direct and primary memberships. The
operator changes the source between generations and checks the audit and
object revisions for writes during each read. A deliberately interrupted
second read must preserve the prior publication and effective grant.
Only the complete resumed generation can establish explicit inactivity.
Check the protected resource with the same session and an unrelated
organization as a control.

An unconfirmed rule cannot confer permission. Removing one group rule
can leave other grants in place. A confirmed departure blocks direct and
mapped access in the affected organization. A return needs newer facts,
a live association and explicit approval.

## What is protected?

**STORY-032–035.** The owner chooses shared, dedicated or enterprise key
control at creation. Rotation keeps that choice. Verify dependencies in
live records, history, copies and backup manifests before retiring a version.
An authorized colleague may read a posted message and attachment. The
author alone can reopen the draft, run the summary request or read its answer.
The [[projects/aiforall/concepts/organization-project-protection|key and recovery guide]]
explains why a deferred request must be authorized again after withdrawal.

[PR #162](https://github.com/Djoe-Denne/IAMRusty/pull/162) established the
three-mode controls, local processing, application snapshot checks and an
isolated physical PostgreSQL restore. Its [deployed run](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50745715920)
used a scripted AD peer. That run supplies no live domain authentication
evidence. The project scope excludes external mailboxes, generic file
services, shared vector stores and external inference.

## Reading the evidence

The [[projects/aiforall/concepts/ci-test-framework-and-artifact-custody|CI evidence guide]]
separates Playwright's contract Twin from deployed k6. Check the exact
source, five inputs, named outcomes, independent writer observations and
cleanup. The three inconsistent identity responses and interrupted page
are controlled faults. Successful AD binds and completed directory reads
must come from Samba.

[CI 50779329933](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50779329933)
tested `7fa2b2d1` on `91d9397c` as `9a8a267b`. All 123 Playwright
journeys passed without retry across four shards. Six covered work sign-in
against the Twin, including an unanswered provider challenge. For a real
logout, the browser keeps a secure cookie. A private `204` followed by a
refused account challenge shows that its old reference cannot open a session.

## What passed on the deployed revision?

[Hosted k6 50780055391](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50780055391)
qualified that same merge on 2026-12-21 with k6 2.3.0 and managed Chrome
for Testing 159.0.8154.112 on Ubuntu. All 18 scenarios, 690 named checks
and 757 k6 HTTP requests passed. The six shards used the same five producer
artifacts. SAN restoration, twelve cleanup receipts and the final revision
check passed.

- **Managed sign-in:** Samba AD 4.19.5 recorded six successful user binds.
  One HTTP service ticket supported four independently challenged Dex
  callbacks. After ticket removal the provider could no longer sign the
  browser in. Password fallback required local MFA. IAM retained two links,
  no upstream credentials and no open session.
- **Access:** two read-only exports yielded two sealed publications. The
  interrupted operation preserved the grant. After resumption the same
  session lost access to one organization and retained it in the other.
  OpenLDAP, SAML, interactive OIDC and SCIM ran independently of Samba.
- **Protection:** the custody case passed all 128 checks, including the
  three key modes, provider refusal, restricted local summaries and an
  isolated PostgreSQL restore. Eleven enterprise records had eleven distinct
  wrapped keys. No preparation or settlement was left pending.

The [delivery record](https://github.com/Djoe-Denne/IAMRusty/blob/master/docs/contracts/enterprise-delivery.md#samba-ad-and-managed-browser-evidence)
links these results to the individual requirements and test jobs.
All 12 stories and 17 technical tasks in STORY-023 have met their 77
acceptance criteria.
