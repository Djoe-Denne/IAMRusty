---
title: Test the behavior, not the harness
category: skills
tags: [skill, testing, ci, workflow]
aliases: [Tests of tests, Test de test, Tester intelligemment, Unused Python test code]
sources:
  - projects/aiforall/references/session-story-003-delivery-wave-20261129.md
  - https://github.com/Djoe-Denne/IAMRusty/pull/65
  - https://github.com/Djoe-Denne/IAMRusty/commit/ed23d8894bd4121b596869f8537a39499d884df1
  - https://github.com/Djoe-Denne/IAMRusty/commit/4097c0199f4e711ba7fe88a9d75dcc5c5334611e
  - https://github.com/Djoe-Denne/IAMRusty/actions/runs/46283878558
summary: Start from an observable failure and a reachable scenario. Keep tests of the harness only when they protect a real verdict, safety boundary, or runner contract.
provenance:
  extracted: 0.38
  inferred: 0.62
  ambiguous: 0.0
created: 2026-11-29
updated: 2026-11-29
---

# Test the behavior, not the harness

## What happened in E3

The immediate question was whether the worker still granted a legitimate request through IAM when its PostgreSQL reader became unavailable. A stalled replication apply worker was already covered, but a stale, readable replica and a lost connection are different faults. The eventual scenario reused the existing disposable campaign, disabled only its reader login, drained that reader's sessions, kept IAM's writer available, and required a protected success with an independently counted IAM fallback. It restored the login even on failure, then required a replica-attributed success and zero additional fallback.

Before that correction, the draft added **770 Python lines to the harness and 1,211 to its tests**. It modeled future reserved-path activation, provisioning, quotas, PostgreSQL ownership, Envoy topology, and phase admission. The live entry point still refused reserved mode. Several helpers were only reachable through synthetic tests; adding those tests to CI did not give the helpers a live consumer. The [cleanup commit](https://github.com/Djoe-Denne/IAMRusty/commit/ed23d8894bd4121b596869f8537a39499d884df1) removed that Python runner delta, retaining the active public Envoy deny and a compact assertion in the existing Helm test. The next commit added the focused outage case and a small regression protecting its oracle.

## Why the work drifted

- **The long-term qualification became the immediate test plan.** Reserved transport and two-worker capacity have real requirements, but neither was necessary to answer the current one-worker connection-loss question. Treating future rollout prerequisites as immediate work hid the cheaper experiment. ^[inferred]
- **Each handoff optimized its own slice.** “This helper has red/green tests” became a credible local completion signal, even as the next assignment depended on another unconnected helper. The coordinator kept accepting slices without asking for a full call chain from an existing entry point to a result that could change the delivery decision. ^[inferred]
- **Offline progress substituted for the missing live proof.** Scarce local build space and the lack of an admitted live run made offline work available, but availability did not make it higher-value. A failure caused by a missing module or selector can guide implementation; it is weak evidence that the test detects the product failure. Adding more such checks can move the dashboard while leaving the main uncertainty untouched. ^[inferred]
- **The fixture started proving more about itself than the product needed.** Identity, capacity and restoration checks are legitimate when they make an authorized experiment trustworthy. Absent a scheduled scenario that depends on them, they become maintenance and failure surface. The coordinator owns that scope decision; the Build largely followed the assignments it received. ^[inferred]

## Before adding a test or fixture

1. **Name the failure in one sentence.** State the behavior, the fault, and the bad implementation that should turn the result red. For E3: if the worker cannot read PostgreSQL and never calls IAM, the protected request or the independent IAM call count must fail.
2. **Trace the caller first.** Name the current CI job or E2E entry point, the exact scenario, and the artifact or assertion someone will inspect. If the only caller is a test for the proposed helper, keep the idea in a design note until the real caller exists. A temporary helper while wiring one vertical slice is fine; do not promote it to required CI by itself.
3. **Reuse the smallest existing execution path.** Pick the lowest level that can observe the failure: unit for a decision rule, integration for an actual database contract, E2E for failover between real components. Reuse existing fixtures and counters. Prefer one positive under the fault and one restoration control to a second runner that reproduces the entire platform.
4. **Test the test only when a defect could falsify a result or cause harm.** Here, a mock returning `200` without an independent IAM counter increment must fail, and a partially applied fault must still restore the login. Those are useful meta-tests. Checking every intermediate synthetic receipt in an unused runner is not. The Helm assertion also earns its place because an actual rendered route controls real fixture traffic.
5. **Make the pipeline cost explicit.** Before adding a required job, suite or separate fixture, name the unique risk it covers, the cheaper alternative, and the ongoing cost: startup, fan-out, secrets, storage, flakiness, cleanup and ownership. Reuse an existing lane if it supplies the same signal. Do not claim a runtime improvement from a line-count reduction unless measured.

These are review questions, not another mandatory framework. Before each new agent dispatch, the coordinator should ask for the next observable result and its actual caller. If the same live dependency remains blocked and the next proposal only adds another offline prerequisite, surface the blocker or reduce scope. At review, remove tests that only defend deleted prototypes and keep checks that still distinguish a real fault at their own boundary. ^[inferred]

## Bound the conclusion

One worker falling back successfully proves that path for this simulated fault. It does not prove shared capacity, reserved transport trust, or every outage shape. A future two-worker experiment needs its own workload and independent IAM admission observations. Keep that limitation visible instead of building its whole pipeline during the smaller test. ^[inferred]

Related: [[projects/aiforall/concepts/qa-proportionate-proof]], [[projects/aiforall/concepts/functional-catalogue-and-test-evidence]], [[projects/aiforall/skills/testing-k6-fixture-first]], [[projects/aiforall/references/session-story-003-delivery-wave-20261129]].
