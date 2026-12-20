---
id: STORY-022.07
title: Investigate password login capacity and authenticated traffic under load
status: In Progress
assignee: []
created_date: '2026-12-20T09:28:29Z'
updated_date: '2026-12-20T09:39:44Z'
labels: []
dependencies: []
documentation:
  - docs/contracts/cryptography-results.md
  - docs/plans/story-022-security-max-qualification.md
parent_task_id: STORY-022
priority: high
type: spike
ordinal: 74000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Follow-up to STORY-022 E8 and STORY-022.02 criterion 4. The delivery accepts a documented capacity limitation. The target remains 60 successful eligible logins per second. Determine which resource limits useful throughput and which improvement is worth testing first. Keep Argon2id v19 at 512 MiB, t=3, p=4, separate key custody, browser proof, factor policy, writer checks, revocation and overload protection. No deployment change or automatic downgrade is authorized. See [measurements](docs/contracts/cryptography-results.md) and [protocol](docs/plans/story-022-security-max-qualification.md).
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Reproduce the two-worker baseline on identified hardware. Separate offered, refused, failed, late and successful in-window operations and report per-run P50/P95/P99, CPU, peak memory and recovery.
- [ ] #2 Measure successful session issuance and authenticated reads separately and together. Identify limiting resources and quantify user-visible impact under the deployed limits, preserving factor, revocation and browser checks.
- [ ] #3 Compare bounded concurrency, independent replicas and hardware or provider capacity with an unchanged security profile. Record measured gains, resource and cost estimates, refusal rates, latency and unknowns. Keep modeled numbers separate from observed ones.
- [ ] #4 Recommend a measured operating envelope or an explicit no-go against 60 successful eligible logins/s and the proposed end-to-end P95 of 1000 ms, with a reproducible experiment and a rollback criterion for the next change.
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
Start with the three reference windows and the isolated IAM test of existing sessions alongside sign-ins. Instrument time spent in the verifier, provider, writer, and proof path. Then compare a single controlled change at a time to the baseline on approved hardware. Confirm the full browser and gateway journey before any capacity claim.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Initial value: avoid provisioning from an unverified linear extrapolation. Estimate: 3 to 5 engineering days for the controlled investigation after a representative test environment is available. The first two 600 s windows completed 1428 and 1464 password verifications in time out of 36000 offered each. These are component results only. The existing qualification decision stands until new evidence is accepted.

Three same-binary 600 s windows on the Ryzen 9 9950X, 64 GiB DDR5, Windows 11 Pro and local OpenBao 2.6.2: 2.38, 2.44 and 2.48 password verifications/s; 4380 in time, six late, 103614 shed out of 108000. No missed schedule, timeouts, unavailability or mismatch. Recovery succeeded each time. Latencies, CPU, peak memory, overload and binary identity are recorded in docs/contracts/cryptography-results.md. This closes only the component baseline. E8 remains open.
<!-- SECTION:NOTES:END -->
