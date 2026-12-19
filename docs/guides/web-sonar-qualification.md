# Qualify the Web Sonar TypeScript profile

Use the independent project and gate defined in
[ADR 0509](../adr/0509-independent-web-quality.md). This procedure records
rule decisions; it does not provision SonarCloud resources or change the
Rust profile.

Current delivery uses the canonical `Djoe-Denne_IAMRusty` monorepo project
under ADR 0501 for Web TypeScript analysis and LCOV. Separate no-token producer
and admission jobs create and validate the evidence before the Sonar job
downloads it. ADR 0509 remains a proposed independent-project alternative; the
promotion procedure below does not describe that current canonical-project
wiring.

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

### Active parameterized rules

The pilot keeps the observed effective settings. These are acceptance
criteria for comparing analyzer behavior, not unaudited overrides.

| Key (`typescript:`) | Observed parameter and decision |
|---|---|
| `S101` | Keep the inherited PascalCase format (optionally `$`-prefixed). It fits TypeScript class names and has no current React component naming impact. |
| `S107` | Keep the maximum of 7 function parameters; use a cohesive object when callers have too many independent inputs. |
| `S1479` | Keep 30 switch cases; review genuinely large finite-state dispatches individually. |
| `S2004` | Keep a maximum nesting of 5; review complexity in component callbacks before creating abstractions. |
| `S2068` | Keep the four password terms (`password`, `pwd`, `passwd`, `passphrase`). Distinguish labels and synthetic fixtures from credentials during triage. |
| `S2999` | Keep `considerJSDoc=false` for typed application code. Qualify JavaScript build tooling separately. |
| `S3776` | Keep cognitive complexity 15; compare realistic loader and component branches. |
| `S4275` | Keep `allowImplicit=false`; a property accessor should clearly use the backing field it exposes. |
| `S5693` | Keep catalog sizes 2,000,000 and 8,000,000 bytes for the rule. These are not oodhive API limits; the Rust/Envoy contract owns runtime admission. |
| `S5843` | Keep regex complexity 20; investigate readability separately from the ReDoS finding `S5852`. |
| `S6418` | Keep sensitivity 5.0 and inherited secret terms. Independently validate true/false positives and keep GitHub-native prevention. |
| `S6478` | Keep `allowAsProps=false` and the inherited render-prop name pattern. Verify approved render-prop usage and rejected nested component definitions separately. |
| `S6747` | Keep the unset whitelist. Qualify known DOM attributes and legitimate framework/custom tags before any scoped exception. |
| `S7718` | Keep the inherited catch-name expression. It is a convention, not a guarantee of correct error handling. |

## Promotion

Run representative good/bad type and framework fixtures with the
qualified analyzer. Sample overlapping findings; keep tighter local lint
and tested runtime assertions when they cover risk better than exclusions.
Review the rule register and parameter diff with the existing security and
quality reviewers before binding a custom profile.

For hosted acceptance of this proposed independent project, create a Web-only
baseline and use Web LCOV from successful tests of the exact source. Use
`web/` as the scanner project base for its `sonar-project.properties`, and
bind the proposed `Djoe-Denne_IAMRusty_Web` key to the same repository. The
current CI instead admits its attempt-specific LCOV artifact to the canonical
monorepo gate after separate no-token production and admission jobs; it does
not admit that artifact to this proposed independent gate. Receipts establish
freshness and structural consistency, not honest execution by a malicious
producer. Prove a missing, mismatched or empty artifact is rejected. Prove a
failing Web gate, unchecked security hotspot, and insufficient coverage or
duplication regression cannot pass even with green Rust. Verify same-repo,
fork, Dependabot and unrelated PR behavior before turning on required
enforcement. Repeat the catalog reconciliation when the analyzer or inherited
profile changes.
