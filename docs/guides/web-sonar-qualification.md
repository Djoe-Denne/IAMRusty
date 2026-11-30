# Qualify the Web Sonar TypeScript profile

Use the independent project and gate defined in
[ADR 0509](../adr/0509-independent-web-quality.md). This procedure records
rule decisions; it does not provision SonarCloud resources or change the
Rust profile.

## Qualification inventory

Start from the full SonarCloud TypeScript rule catalog for the target
organization, not the analyzer's findings on current code. Record the date,
profile key, every page total, rule identity and state, rule scope, quality
impact, activation and both catalog and inherited parameters. Require
unique keys and reconciliation against the complete catalog. Include
inactive, deprecated, security and hotspot rules. Verify actual hotspot
handling in the analyzer and UI; legacy type labels alone are insufficient.

The initial catalog at `djoe-denne06`, 2026-11-30, contained 609 rules:
497 active and 112 inactive in the built-in comprehensive TypeScript profile.
This is the input count, not the number of rules behaviorally qualified.
Reconcile an exact snapshot with:

```text
python -B ops/ci/web_sonar_catalog.py --organization djoe-denne06 --profile AYbROp8k4tZUggCHEZPE
```

Save UTF-8 output outside Git before review. The inventory includes per-rule
application fields and default versus profile parameters. Use it as the
input to the decision register; a catalog row is not a decision.

For each exact key, record its applicability to browser, test or build
code, likely precision, interaction with lint/CodeQL and a decision:
retain, activate, tune, defer or exclude. Record default and effective
parameters separately and give a specific reason. Do not blanket-disable
security checks by framework tag or turn a local lint override into a
repository-wide exception. Apply the same review discipline to inactive
rules that could fill a gap. A shared, explicitly referenced rationale is
acceptable for equivalent rules; it still needs an entry per rule.

## Pilot rule decisions

- Retain `tssecurity:S5696`, `S5131`, and `S5146` for DOM injection,
  reflected injection, and unsafe redirects respectively. Retain
  `typescript:S4502` and `S5122` for CSRF/CORS, `S2068` for credentials,
  and `S5852` for regex reliability. Verify live edge and session
  controls separately.
- Retain `typescript:S6544` and `S9383` for promise misuse and `S2486`
  for ignored exceptions. Typed ESLint provides immediate feedback.
  Retain `S3776` at its inherited threshold of 15 until a concrete comparison
  justifies a different value. Coverage and duplication remain gate metrics.
- Retain `typescript:S6478`, `S6442`, `S6443`, `S1082` and `S6847` for
  React and semantic interaction. Trial currently inactive `S6440` and
  `S4325` on approved fixtures before activation. Defer `S4326` because
  redundant awaits are style-sensitive and `S106` in favor of a scoped
  sensitive-logging policy. Recheck these choices against analyzer drift.
- Timers, listeners, fetch cancellation, cache size and detached DOM
  require runtime evidence and the frontend performance reviewer as
  applicable. Static analyzer coverage does not establish teardown.

### Inactive security rules: initial dispositions

These are proposed rule decisions. None changes the hosted profile yet.

| Key (`typescript:`) | Proposed decision | Rationale and qualification |
|---|---|---|
| `S1525` | Enable | A debugger statement can pause browser execution. Verify against existing ESLint `no-debugger`; qualify the Sonar signal without disabling local lint. |
| `S2817` | Enable | Web SQL is not an approved storage surface. Verify the rule recognizes actual browser calls and does not report unrelated app functions. |
| `S4721` | Trial for Node/build scope | Running commands through a shell is relevant to privileged tooling, even though browser application modules should have no process access. Confirm the scanner scope includes the intended tool files before relying on it. |
| `S5604` | Trial for Web APIs | Camera, location, and similar permission requests need explicit approval. Confirm the rule detects relevant APIs and retain manual capability review. |
| `S5691` | Defer | Current static serving is Rust/Envoy. Verify asset and API failures at that boundary; re-evaluate if a production Node file server is introduced. |
| `S5730` | Defer for current server topology | This Express-tagged check is not proof of the delivered edge policy. Assert mixed-content restrictions through Envoy/browser evidence. |
| `S5732` | Defer for current server topology | Frame protection is owned at the HTTPS edge. Retain the runtime header assertion, and re-evaluate an Express integration if introduced. |
| `S5757` | Trial | Sensitive logging crosses browser, build and server boundaries. Compare the rule against approved logging examples and CodeQL signal; retain the privacy review. |
| `S5759` | Defer for current server topology | Client-IP forwarding is an edge responsibility here. Reassess if Node starts proxying production traffic. |
| `S6304` | Defer for Web | IAM policy is deployment or infrastructure code. Check it in the controlling deployment scope, and re-evaluate if infrastructure-as-code moves to TypeScript. |

Inventory provenance: 583 ready and 26 deprecated; 14 active rules have
catalog parameters. Keep deprecated keys in the ledger with their
replacement or removal reason. This pilot covers all ten catalog entries
labelled inactive vulnerabilities; the remaining rules and behavioral
qualification still need a recorded disposition before profile promotion.

## Promotion

Run representative good/bad type and framework fixtures with the
qualified analyzer. Sample overlapping findings; keep tighter local lint
and tested runtime assertions when they cover risk better than exclusions.
Review the rule register and parameter diff with the existing security and
quality reviewers before binding a custom profile.

For hosted acceptance, create a Web-only baseline and use Web LCOV from
successful tests of the exact source. Use `web/` as the scanner project
base for its `sonar-project.properties`, and bind the proposed
`Djoe-Denne_IAMRusty_Web` key to the same repository without modifying
the existing Rust project's scope. The current CI publishes a separate
attempt-specific LCOV artifact; it does not yet admit it to a Sonar gate.
Prove a missing, mismatched or empty
artifact is rejected. Prove a failing Web gate, unchecked security hotspot,
and insufficient coverage or duplication regression cannot pass even with
green Rust. Verify same-repo, fork, Dependabot and unrelated PR behavior
before turning on required enforcement. Repeat the catalog reconciliation
when the analyzer or inherited profile changes.
