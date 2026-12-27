# oodhive product delivery workflow

## Refine and select work

1. Agree on a product story and numbered observable examples with the user
   through the [product story workflow](product-story-workflow.md).
2. The primary `build` session refines the approved story. Compare each
   acceptance example with current code and tests; distinguish covered,
   missing, and unverified behavior. Use `aiforall-story-handoff` when
   reconciling an approved story with a specific Git revision. Check reuse
   before proposing new work. Record the rationale, expected outcome,
   alternatives, verification, dependencies, expected value, and rough
   effort in each authorized Backlog delivery task. Cite the story, example
   IDs, and relevant ADR or contract. Send open structural decisions to
   `architecte` when delegation is authorized; return changes of product
   intent to the user. Record external dependencies' compatibility,
   maintenance, security, and operational costs.
3. Among unblocked tasks, choose the best value for the effort first. When
   there are no meaningful quick wins, select the work that unlocks the most
   valuable downstream tasks. Do not start a task because it has a high score
   or many dependents if it is still blocked.

## Design, then test

4. `architecte` resolves open structural decisions before implementation.
   Record the choice, its trade-offs, and the evidence that supports it.
   Evaluate architecture suggested in the product workshop as an option.
   The [architecture check](agent-workflows.md#rust-architecture-check) handles
   routine placement and dependency rules.
   Complex work or a change to architecture gets a `Proposed` ADR and any
   required contract in [`docs/contracts/`](../contracts/README.md). Refer to
   existing contracts where sufficient. Before dependent tests, agree on
   the observable API, event, or equivalent boundary. Product changes go
   back to the user; a proposed ADR is not self-ratified by its author.
5. `test-engineer` chooses the simplest sufficient proof of the agreed
   contract. Reuse a test that already catches the relevant failure; add or
   extend a test only for an uncovered regression risk or a required proof.
   If there is no gap, report why no new test is needed. Record both the
   backend k6 decision and the **Security boundary impact** triage below for
   each story. Whenever a trust boundary is touched, write executable negative
   (abuse-case) tests in red before implementation so security invariants are
   verified mechanically rather than left as prose. For user-facing slices,
   verify the affected integration boundary and end-to-end journey; existing
   evidence must actually cover the changed acceptance example.
   Reuse existing fixtures and follow ADR 0200–0202. Keep the command,
   revision, and expected failing assertion. Infrastructure failure is not
   red. Use only authorized runtime. If required E2E cannot run, record it
   as `Unverified` and resolve the blocker before claiming red.
6. `implementer` makes those tests green, refactors, reruns the affected
   checks, and self-reviews the diff. Do not weaken the approved oracle;
    revise a contract or test only for a documented reason and reverify it.

### Triage security boundary impact before implementation (Turn 0)

Before writing the first line of code or test, record a fast triage line:

- `Security boundary impact: none` (for pure docs, internal refactors without
  surface changes, or visual-only UI work — zero extra ceremony), **or**
- `Security boundary impact: touched (<surfaces>)` whenever the task adds or
  changes an HTTP route/verb, authentication or OpenFGA/RLS authorization,
  multi-tenant persistence, secrets/crypto, outbound network calls, Kubernetes/
  Envoy manifests, CI workflows, or `ops/architecture-check` /
  `crates/security-invariants` rules.

When `touched`, `architecte` (or the primary session before the first edit)
records a concise 4-part block before implementation:

1. **Exposed surface:** new or altered endpoint, verb, trust boundary, data
   flow, secret, or manifest capability.
2. **Abuse cases (2–3 concrete scenarios):** *An [attacker] with [prerequisites]
   can [action] leading to [impact on asset]* (covering any story `A1..An`
   criteria plus cross-layer interactions such as Rust ↔ SQL RLS ↔ Envoy ↔ K8s).
3. **Control by construction:** preferred safe primitive (`RouteBuilder` auth +
   permission guard, `ScopedTenantTxn`, `StartupChecklist` `HARDENED-*`,
   `ARCH*` invariant) so the abuse cannot compile or pass local preflight.
4. **Negative oracle:** exact failing test(s) (`unit`, integration, or k6) that
   `test-engineer` must introduce before implementation.

### Decide whether the story needs backend end-to-end coverage

Before implementation, identify the acceptance examples whose outcome depends
on the deployed backend path: ingress or TLS, authorization or session
admission, cross-service calls, or the backing systems used by the story.
Record `Backend k6 E2E: required`, `covered`, or `not needed`, with the
affected example IDs and the reason. Use `covered` only if a named catalogue
scenario already asserts the changed behavior through that deployed path.

When k6 coverage is required, add or extend a scenario in the same delivery
and register it using the [k6 scenario contract](../contracts/k6-scenario-registration.md).
Exercise the real backend entry point through the deployed edge on an
authorized target. A Rust integration test or a Web test with a simulated
backend can cover a different layer; neither satisfies this decision.
Use `not needed` for examples that do not depend on the deployed backend,
such as documentation-only changes or UI focus behavior.

### Architecture exploration handoff

When an open decision needs code exploration, preserve the evidence the next
worker needs as a short, private note in the task's `.tmp/` evidence directory,
outside disposable worktrees. The primary session supplies the absolute
destination and records it in the ledger. `architecte` writes the note there,
or returns its contents if the assignment is read-only. Pass the note with
the contract and test evidence, including on resume.

Record only what helps the next worker start or verify the approach:

- **Scope and revision:** task, inspected Git SHA, and any local diff that
  affects the findings.
- **Verified starting points:** repository-relative file paths and symbols
  (lines if useful), what each owns, relevant callers and tests, and the
  evidence behind the observations.
- **Suggested changes:** likely edit points, why they look suitable, a focused
  test or check, and any known gaps or uncertainties. Separate observations
  from guesses; link the agreed contract and any governing ADR separately.

Read the note before rediscovering the code. Verify the relevant pointers in
the implementation checkout and test the suggested approach. The note is a
starting point, not an exhaustive file list or a prescribed implementation.
If the checkout or tests contradict it, choose another approach within the
agreed contract and record what changed and why in the return handoff. Escalate
only when a change would cross an agreed boundary, alter the contract or
approved intent, or require more authorization.

## Review and close

7. For behavior-changing delivery work, request independent reviews from
   `correctness-reviewer` and `test-reviewer` on the exact diff, contract,
   and evidence. Run `security-reviewer` (always in a fresh context) on trust
   boundaries, access control, sensitive data, secrets, material dependencies,
   and any change to deterministic security rules (`ops/architecture-check`,
   `crates/security-invariants`, security hooks); HIGH and CRITICAL findings
   block delivery and must note a `Mechanization candidate` when the bug class
   can be enforced deterministically. Use `rust-perf-reviewer` for Rust
   ownership, concurrency, allocation, and measured performance risks. For Web
   work, use the [frontend delivery guide](frontend-delivery.md) to select the
   independent design and frontend performance reviews.
8. The author fixes findings, reruns the affected checks, and supplies the
   revised diff. Verify closure rather than carrying a stale PASS forward.
9. The primary session records evidence and updates the corresponding
    Backlog task or story through the CLI in the implementation pull request.
    Verify the recorded backend k6 decision and, when required, the named
    scenario's result on the exact candidate revision. If it has not run or
    does not cover the affected example, record that example as `Unverified`.
    Check only verified criteria; stage `Done` only for a fully delivered item,
   so it becomes effective with the merge. Use the exact updated PR head for
   CI and apply the repository's publication and cleanup rules.

Reviewers record findings and do not implement the fixes they review.
Honor the selected profile's tool restrictions as well as its role.
Use the existing runtime and evidence skills when relevant.
