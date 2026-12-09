# oodhive product delivery workflow

## Refine and select work

1. Agree on a product story and numbered observable examples with the user
   through the [product story workflow](product-story-workflow.md).
2. `project-manager` compares the approved intent with code and tests, checks
   reusable designs and external options, and proposes slices. Record the
   chosen local option, rationale, alternatives, known gaps, verification,
   and dependencies in each authorized Backlog delivery task. Cite the parent
   story and example IDs, plus the applicable ADR and implementation contract.
   Record a library or third-party service's costs and implications rather
   than silently adding it.
3. Among unblocked tasks, choose the best value for the effort first. When
   there are no meaningful quick wins, select the work that unlocks the most
   valuable downstream tasks. Do not start a task because it has a high score
   or many dependents if it is still blocked.

## Design, then test

4. `architecte` chooses the technical solution when open, not just the API.
   A product workshop's suggested architecture is an option to evaluate.
   Complex work or a change to architecture gets a `Proposed` ADR and any
   required contract in [`docs/contracts/`](../contracts/README.md). Refer to
   existing contracts where sufficient. Before dependent tests, agree on
   the observable API, event, or equivalent boundary. Product changes go
   back to the user; a proposed ADR is not self-ratified by its author.
5. `test-engineer` chooses the simplest sufficient proof and writes tests
    against the agreed contract. Record the backend k6 decision described
    below for each story in the delivery task or evidence ledger. For
    user-facing slices, prove the failure
   with integration tests and the affected end-to-end journey. Reuse the
   project's fixtures and obey ADR 0200–0202. Keep the command, revision,
   and expected failing assertion. Infrastructure failure is not red.
   Use an authorized runtime only; do not start Kind early contrary to
   `AGENTS.md`. If a required E2E cannot run, record it as `Unverified`
   and have the primary session resolve the blocker before claiming red.
6. `implementer` makes those tests green, refactors, reruns the affected
   checks, and self-reviews the diff. Do not weaken the approved oracle;
    revise a contract or test only for a documented reason and reverify it.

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

Before implementation, preserve the architect's code exploration as a short,
private note in the task's `.tmp/` evidence directory, outside disposable
worktrees. The primary session supplies the absolute destination and records
it in the ledger. `architecte` writes the note there, or returns its contents
for the primary session to save if the assignment is read-only. The primary
session gives `implementer` the absolute path with the contract and failing
test evidence. Pass the same note on resume; do not rely on chat history.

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
   and evidence. Run `security-reviewer` on trust boundaries, access control,
   sensitive data, secrets, and material dependencies; HIGH and CRITICAL
   findings block delivery. Use `rust-perf-reviewer` for Rust ownership,
   concurrency, allocation, and measured performance risks. For Web work,
   use the [frontend delivery guide](frontend-delivery.md) to select the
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
