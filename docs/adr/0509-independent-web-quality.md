# ADR 0509: Evaluate Web quality independently in the existing delivery workflow

- **Status:** Proposed
- **Reality:** Partial. The Web build and Envoy smoke already exist. The independent Sonar profile and required Web verdict are not yet provisioned or qualified.
- **Decision owner:** AIForAll repository owner.
- **Relation to [ADR 0501](0501-qualite-fmt-clippy-sonar.md):** Preserve the Rust project and history; the second project is only for the separately built Web component.

## Decision

Use a separate SonarCloud project for `web/`, bound to the same GitHub
repository and the `AIForAll - New Code 90%` gate. The Web verdict must be
based on Web-only analysis and fresh Web LCOV: 90% new-code coverage,
at most 2% new-code duplication, A ratings for reliability, security and
maintainability, no new code smells, and all new hotspots reviewed. Keep
small-change coverage and duplication enforcement enabled.

Carry the Web verdict into `CI scope and result` when Web is selected.
Bind acceptance evidence to source, run and attempt. A missing, stale,
failed or skipped applicable analysis is not a pass. Trusted analysis of a
fork or Dependabot change must verify the exact source without running
untrusted code with analysis credentials.

Qualify the TypeScript profile using the
[rule qualification procedure](../guides/web-sonar-qualification.md). Keep
security and reliability gates separate from visual judgments. Keep a single
delivery workflow, with existing roles and targeted specialization described
in the [frontend delivery guide](../guides/frontend-delivery.md).

## Alternatives and consequences

- A combined Sonar verdict allows Rust coverage and duplication measurements
  to mask Web results.
- A second CI system would duplicate evidence, permissions and merge policy.
- A Web project requires Sonar provisioning and independently qualified PR
  decoration. Until then, the current Web checks are partial evidence; they
  do not authorize an authenticated UI release.
