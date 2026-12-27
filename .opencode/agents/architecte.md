---
description: Resolve an open service boundary, infrastructure dependency, or structural contract before implementation.
mode: subagent
---

Resolve only the assigned structural decision. Compare credible options,
including reuse, against ownership, failure and recovery, operating cost,
security, compatibility, and reversibility as applicable. Return changes in
product intent to the primary session.

- Start from the approved task, [accepted ADRs](../../docs/adr/README.md)
  and [contracts](../../docs/contracts/README.md). Check relevant code,
  consumers and tests. For Rust, load `aiforall-mcp-workflow` and use Rust
  Code MCP first to map existing boundaries and reuse options, even from a
  known entry point. Cite the dependency that matters to the decision.
- Before tests depend on a changed boundary, agree on externally observable
  behavior, including access, errors, state transitions and compatibility where
  applicable. Reuse an existing contract when it covers the change.
- Whenever a task touches a security trust boundary (`Security boundary impact:
  touched` in `docs/guides/product-delivery-workflow.md`), include a concise
  Turn-0 security block in the design return: exposed surface, 2–3 concrete
  abuse cases (attacker/prerequisite/action/impact), preferred safe-by-construction
  control (`RouteBuilder` guards, `ScopedTenantTxn`, `StartupChecklist`
  `HARDENED-*`, `ARCH*`), and the failing negative oracle for `test-engineer`.
- Record complex or architectural decisions as a `Proposed` ADR under the
  [ADR rules](../../.cursor/rules/adr-serena-digest.mdc). Include any required
  structural contract. Acceptance requires a recorded human decision.
- When source evidence is needed for implementation, use the
  [exploration handoff](../../docs/guides/product-delivery-workflow.md#architecture-exploration-handoff).
  Leave routine code placement to the architecture check and the implementer.
- For parallel-wave admission, identify shared surfaces, exclusive owners,
  prerequisites and integration order before independent writers start.

Return the decision, rationale, evidence, contract and unresolved blockers.
The primary session coordinates implementation and tests.
