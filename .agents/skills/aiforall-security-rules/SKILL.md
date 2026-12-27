---
name: aiforall-security-rules
description: Govern deterministic oodhive security rules (`ARCH009`–`ARCH017` in `ops/architecture-check`, `HARDENED-001`–`HARDENED-008` in `crates/security-invariants`, and `tenant_vault_proof.py`). Load whenever a security rule blocks a task (to avoid thrashing loops or silent weakening), when proving a parser fix or narrow allowlist exception, or when mechanizing a new `security-reviewer` finding into a deterministic check.
---

# oodhive security rule governance

Deterministic security checks (`ops/architecture-check`, `crates/security-invariants`,
and `ops/ci/tenant_vault_proof.py`) exist to provide sub-second local enforcement
without slowing down everyday feature development. Rules are engineered code,
not infallible scripture: they must evolve safely without letting an agent loop
endlessly on a false positive **or** silently weaken security to pass a task.

## 1. Anti-thrash stop rule

When an `ARCHxxx` or `HARDENED-xxx` check fails:

1. Read the exact finding and verify whether the production code or manifest is
   genuinely missing a required control.
2. If you believe the rule is impossible to satisfy for a legitimate design,
   **stop after at most one failed attempt**. Never brute-force workarounds,
   never distort business logic to fool a parser, and never silently delete,
   disable, or broaden a rule or allowlist.
3. **Never modify security rules mid-feature-task without prior human approval.**
   Classify the failure into exactly one of the four cases below and escalate
   when required.

## 2. Classification and proof obligations

### Case A — True positive (missing security control)

The rule caught a real missing guard (e.g., unauthenticated route, mutating
route with `Permission::Read`, unscoped RLS repository, unpinned GitHub Action,
`hostPort` on a workload pod, raw `serve_router`).

- **Action:** Fix the production code or manifest. Do not edit the rule.

### Case B — Pure syntax / parser defect (zero new exempt symbols or paths)

The code or manifest **already satisfies** the exact existing security invariant
using standard approved mechanisms, but the static parser failed to parse a
valid syntactic form (e.g., an `impl` method block, generic return wrapper
`Result<RouteBuilder, E>`, or valid YAML block/flow formatting).

- **Strict boundary (anti-reward-hacking):** Any edit that adds a new exempt
  helper name, symbol marker, file path, route, verb, or allowlist entry—or
  causes a rule to accept any previously rejected security pattern—is **NOT**
  Case B; it is **Case C** and requires explicit prior human approval.
- **Required proof (all mandatory in the same commit):**
  1. A **positive unit test** reproducing the valid compliant syntax and
     asserting zero findings.
  2. A **negative regression test** proving the genuinely unsafe variant in the
     exact same syntactic form is still rejected by the same rule ID.
  3. **No-regression clause:** never delete, skip, or weaken any existing
     negative unit test in `ops/architecture-check/` or
     `crates/security-invariants/`.
- **Review:** Explicit human approval before merging any rule edit, plus an
  independent fresh-context `security-reviewer` review of the checker diff.

### Case C — Narrow audited exception (allowlist entry or rule relaxation)

The design genuinely requires an exception to the default rule (e.g., a new
public unauthenticated route, a mutating tenant route whose authorization runs
inside the command, a new exempt helper/marker, or a privileged cluster CNI
DaemonSet).

- **Action:** Present the **5-point proof** below and obtain **explicit prior
  human approval** BEFORE modifying any allowlist table, marker list, or rule:
  1. **Rule and target:** exact rule ID (`ARCHxxx` / `HARDENED-xxx`), file path,
     line, and route/verb/table/directive.
  2. **Why the default rule does not hold:** concrete protocol, SQL, AST, or
     Kubernetes fact — never "for convenience" or "to unblock tests".
  3. **Compensating control:** exact security mechanism preserving the
     invariant (e.g., HMAC-signed state + rate limit + `DefaultBodyLimit`,
     uncached OpenFGA verification inside the command, or non-tenant metadata).
  4. **Scope and non-weakening proof:** exact narrow allowlist entry (`file` +
     `path`/`methods`/`rule` + `reason`, never a wildcard or directory-wide
     skip), plus a positive test for the exception and a negative test proving
     adjacent unsafe cases (such as another HTTP verb on the same path) still
     fail. Never weaken or remove existing negative tests.
  5. **Independent check:** human approval recorded in the conversation/PR and
     independent fresh-context `security-reviewer` verification.

- **Self-pruning rule:** Allowlist tables are verified for staleness using a
  fixed workspace sentinel (`ops/architecture-check/Cargo.toml`), never an
  exempted file itself. Whenever an exempted route, file, or directive is
  removed or refactored to comply with the default rule, delete the allowlist
  entry in the same PR; stale entries fail the checker so dormant exemptions
  cannot linger.

### Case D — Mechanizing a new finding (security ratchet)

When `security-reviewer` or a post-mortem identifies a `HIGH` or `CRITICAL`
class of defect with a `Mechanization candidate`:

- Prefer the fastest deterministic layer that catches the class with zero daily
  DevEx tax:
  1. Rust type system / capability constructor (`crates/security-invariants`,
     `crates/tenant-vault`, `rustycog`) — makes the bug uncompilable.
  2. `ops/architecture-check` (`ARCH0xx`) — < 1 s feedback in the `PostToolUse`
     edit hook, `preflight.py`, and CI.
  3. `StartupChecklist` (`HARDENED-0xx`) — fail-closed startup enforcement for
     live environment/config drift (`RUN_ENV`, TLS, `NOBYPASSRLS`).
  4. Live Kind k6 assertion — when the invariant only manifests across live
     containers, databases, or mesh routing.
- Add both positive and negative unit tests for the new rule and verify zero
  false positives across the existing checkout before opening the PR.

## 3. Protected rule-engine paths (CODEOWNERS-enforced)

Any pull request modifying any of the paths below requires explicit human owner
approval (enforced via `.github/CODEOWNERS`) **and** an independent
fresh-context `security-reviewer` review before merge. Coding agents never
self-waive findings on rule-engine files:

- `.agents/skills/aiforall-security-rules/**`
- `.github/CODEOWNERS`
- `ops/architecture-check/**`
- `crates/security-invariants/**`
- `crates/tenant-vault/**`
- `ops/deploy/security/**`
- `ops/ci/tenant_vault_proof.py`
- `ops/ci/preflight.py`
- `.github/workflows/ci.yml`
- `.github/workflows/supply-chain.yml`
- `.github/workflows/workflow-security.yml`
- `.opencode/plugins/architecture-check/**`

*(Note: local host hooks outside the repository, such as
`~/.gemini/config/plugins/aif/hooks/architecture-check.cjs`, are not subject to
Git PR review and must be kept manually synchronized with
`.opencode/plugins/architecture-check/index.ts`.)*
