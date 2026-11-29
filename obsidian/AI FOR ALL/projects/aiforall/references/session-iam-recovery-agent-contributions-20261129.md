---
title: >-
  IAM delivery and recovery agent contributions
category: references
tags: [iam, testing, architecture, workflow]
sources:
  - docs/missions/20261128-password-recovery-replica-qualification.md
  - docs/contracts/iam-password-reset-email-cooldown.md
  - docs/contracts/password-recovery-replica-admission.md
summary: >-
  Contribution inventory for 37 native child sessions on IAM delivery, split between design, implementation, testing, static review, and stopped work.
provenance:
  extracted: 1.00
  inferred: 0.00
  ambiguous: 0.00
created: 2026-11-29
updated: 2026-11-29
---

# IAM delivery and recovery agent contributions

The local OpenCode API resolved one root, 37 direct children, and no further descendants through the ingestion request. The paginated read counted 7,820 native message records; the private projection retained 1,035 visible text records for distillation. No transcript, private workshop notes, tool payloads, or internal reasoning are part of this publication. Independent Build sessions were not native descendants of this root; their published outcomes are recorded in the [[projects/aiforall/references/session-iam-recovery-delivery-20261129|session summary]].

## Reset email coordination (7)

1. **Test reviewer — reset email verification:** reviewed the final authority coverage and SMTP witness; found no new regression in the scoped diff.
2. **Implementer — IAM delivery authority:** implemented the authority slice and handed off the final Telegraph SMTP test-quality adjustment for integration.
3. **Correctness reviewer — SMTP delivery:** closed the standalone wiring finding after the dedicated capability was provisioned for both services.
4. **Security reviewer — email recovery:** cleared the isolated capability bootstrap, loading and scope in the reviewed delta.
5. **Rust performance reviewer — reset coordination:** checked transaction lifetime, recipient-before-event lock order and bounded attempts; no material regression identified.
6. **Test engineer — fixed pause regression:** identified a focused composition using a second logical IAM database in the fixture-owned PostgreSQL container; the primary session owns the evidence of execution.
7. **Architect — fixed reset recovery:** specified the IAM-writer authority, fixed pause, SMTP outcome semantics and standalone versus monolith transport.

## Bounded session admission and PostgreSQL projection (11)

8. **Test reviewer — gateway regression:** closed the scoped test findings and explicitly deferred the deployed gate to the qualification task.
9. **Correctness reviewer — gateway decisions:** verified same-generation proof renewal, retention of expiry bounds and writer privileges in the corrected delta.
10. **Security reviewer — gateway trust:** cleared the exact static delta and checked 29 manifest hashes; did not execute tests or deploy.
11. **Correctness reviewer — migration transactions:** raised a downgrade lock-order concern; use the final published migration and qualification to assess the resolution.
12. **Security reviewer — projection grants:** checked the writer fence, canonical epoch constraint, transactional trigger and grants in the migration.
13. **Test engineer — PostgreSQL red oracle:** froze the logical-subscriber failure boundary and added green qualification after it; did not claim a run from the final handoff.
14. **Implementer — transactional projection:** delivered the projection migration slice and its registration for integration.
15. **Architect — bounded revocation:** designed PostgreSQL logical replication inside `ext-authz` with bounded IAM fallback, without adding a service.
16. **Test reviewer — IAM epoch tests:** verified test isolation and that production stayed byte-identical across the reviewed follow-up.
17. **Correctness reviewer — IAM epoch slice:** verified the test fixture restructuring preserved the contract and downgrade guard.
18. **Security reviewer — IAM epoch:** checked writer authority, recovery atomicity and admission boundary of the IAM-side slice.

## Profile, saved-address verification, TOTP, and deployed LINK (14)

19. **Correctness reviewer — profile writer:** verified strict PATCH semantics, HTTP mappings and atomicity.
20. **Security reviewer — saved address:** verified redaction at the ordinary outbox publication boundary without changing the forwarded event.
21. **Test reviewer — verification evidence:** closed the scoped red/green and diagnostic privacy findings.
23. **Test reviewer — TOTP evidence:** verified the exact delta and retained limits on the evidence envelope.
24. **Correctness reviewer — saved-address verification:** checked ownership, exact address binding, one-shot proof use and transactional outbox.
25. **Test reviewer — profile evidence:** compared the unchanged production and migration delta and closed the scoped test findings.
26. **Security reviewer — TOTP:** checked writer-side proof revalidation, dedicated key handling, and fail-closed behavior.
27. **Correctness reviewer — TOTP activation:** checked activation/cancellation, atomic code consumption and preserved neighboring auth flows.
28. **Rust performance reviewer — TOTP:** checked move/borrow behavior and that one-shot dispatch did not clone or retry commands.
29. **Security reviewer — profile boundary:** checked verified principal ownership, non-editable security fields and database-enforced uniqueness.
30. **Test reviewer — provider LINK:** matched the deployed-gate patch and reviewed exact proof-state oracles.
31. **Correctness reviewer — provider email behavior:** checked API paths and evidence catalogue cardinalities: 23 requests, 33 LINK checks, 67 total checks.
32. **Security reviewer — attestation:** checked that the hosted exception was limited to the exact GitHub callback and left other providers and production configuration unchanged.
37. **Test engineer — profile regression:** drafted the exact persisted-avatar oracle and identified the missing update-route contract during preparation.

## Preparation and prerequisite checks (5)

22. **Architect — initial reset cooldown design:** preparation session; stopped without a visible final handoff. Later design and delivery are tracked separately above.
33. **Test engineer — initial deployed LINK coverage:** preparation session; stopped without a visible final handoff. The subsequent Build lot and hosted run supply the delivered evidence.
34. **Project manager — project reopening:** reported the organization archive/unarchive and project-attribution prerequisites missing at the inspected revision.
35. **Architect — initial TOTP design:** preparation session; stopped without a visible final handoff. The implemented slice is credited to its published delivery and reviewed delta.
36. **Architect — initial saved-address design:** preparation session; stopped without a visible final handoff. The published delivery and focused reviews supply the outcome.

These entries describe scoped handoffs and reviews. A static review verdict is not a test result. For board status, see [[projects/aiforall/product-stories]]; for proof conventions, see [[projects/aiforall/concepts/functional-catalogue-and-test-evidence]].
