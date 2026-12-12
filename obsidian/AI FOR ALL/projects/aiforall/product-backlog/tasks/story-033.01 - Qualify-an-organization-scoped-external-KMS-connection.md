---
id: STORY-033.01
title: Qualify an organization-scoped external KMS connection
status: Accepted intent
assignee: []
created_date: '2026-12-12T15:59:54Z'
labels:
  - enterprise
  - technical
dependencies:
  - STORY-032.01
documentation:
  - docs/adr/0307-workload-identity-port.md
  - https://docs.cloud.google.com/kms/docs/ekm
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-033
type: task
ordinal: 70000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Specify the key-reference, capability and authorization contract for a customer-controlled KMS. Compare provider integrations without mandating one cloud vendor.

**Covers:** [STORY-033](story-033%20-%20Connect-my-enterprises-external-KMS.md), E1–E3. **Relative effort:** L.

- Epic: [STORY-023](story-023%20-%20Enterprise-sign-in-directory-access-and-organization-encryption.md)
- Related: [STORY-022.05](story-022.05%20-%20Qualify-the-SECURITY-MAX-TLS-encryption-and-key-custody-profiles.md)
- Depends on: [STORY-032.01](story-032.01%20-%20Define-organization-encryption-coverage-and-recovery-boundaries.md)

References: [Workload identity](../../../../../../docs/adr/0307-workload-identity-port.md) · [External key custody example](https://docs.cloud.google.com/kms/docs/ekm) · [Cryptographic qualification plan](../../../../../../docs/plans/story-022-security-max-qualification.md)
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 E1 - Qualify a first provider in an isolated environment using a non-exported master key. Document version support, identity requirements, cost, latency, availability and rotation constraints. Distinguish simulated from provider-backed evidence.
- [ ] #2 E2 - Demonstrate scoped connection tests and activation, refused changes across organizations, preserved active configuration on failure and redacted status and audit records.
<!-- AC:END -->
