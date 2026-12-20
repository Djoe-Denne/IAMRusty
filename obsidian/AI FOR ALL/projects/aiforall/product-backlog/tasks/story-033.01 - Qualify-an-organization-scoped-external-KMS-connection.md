---
id: STORY-033.01
title: Qualify an organization-scoped external KMS connection
status: Done
assignee: []
created_date: '2026-12-12T15:59:54Z'
updated_date: '2026-12-20T13:24:06Z'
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
- [x] #1 E1 - Qualify a first provider in an isolated environment using a non-exported master key. Document version support, identity requirements, cost, latency, availability and rotation constraints. Distinguish simulated from provider-backed evidence.
- [x] #2 E2 - Demonstrate scoped connection tests and activation, refused changes across organizations, preserved active configuration on failure and redacted status and audit records.
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Backend k6 E2E: required (E1-E2). Qualify a restricted TLS OpenBao 2.6.2 Transit identity and scoped references independently of browser simulations. Check the same binding on the deployed edge.

Native [OpenBao Transit 2.6.2](https://openbao.org/docs/2.6.x/api/secret/transit/) with private TLS roots, non-exportable derived aes256-gcm96 keys and independent restricted roles was exercised in it-7982c202b1cf4173b0e3b8127741e6f1. Each call requires a reachable provider. The client sets two-second connection and four-second request timeouts with no automatic retry. A write uses four provider requests; a ready read uses two. No external tariff or production availability was measured. [Hosted c64cb746](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50596629738) confirmed three policies, scope refusal and preservation of the working key. See docs/contracts/organization-custody.md for the operating limits.

Confirmed by [50600215599](https://github.com/Djoe-Denne/IAMRusty/actions/runs/50600215599) on ad0a25c9 with matching producer, final revision and both cleanups. The provider was an isolated OpenBao Transit deployment; the two administrators and all data were synthetic.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Qualified OpenBao Transit 2.6.2 in the isolated software profile. Verified scoped non-exportable keys, first activation, wrong-scope refusal, preserved active configuration and redacted status. The contract documents request counts, configured deadlines and availability constraints.
<!-- SECTION:FINAL_SUMMARY:END -->
