"""Mechanical CI latency, shard-budget, and pipeline anti-regression gate.

Runs offline in <1s (no Docker, Kind, network, or Cargo binary required) and is
enforced in CI (`infra-static`), unit tests (`ops/tests/test_ci_budget.py`), and
`.githooks/pre-commit` so future PRs cannot silently bloat k6 E2E or Rust
coverage shards or reintroduce serialized workflow bottlenecks.

Do not raise the budget ceilings below to silence a violation without explicit
owner approval: split the heavy scenario, add/rebalance a shard, or extract
shared setup instead.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))
sys.path.insert(0, str(ROOT / "ops/tests/k6/ci"))

import pipeline  # noqa: E402


# --- Mechanical budget ceilings (require explicit owner approval to raise) ---
K6_MAX_SHARD_TIMEOUT_SECONDS = 550
K6_MAX_SHARD_CHECKS = 225
K6_MAX_CASE_TIMEOUT_SECONDS = 540
K6_MAX_CASE_CHECKS = 220

RUST_MAX_SHARD_WEIGHT = 320
RUST_MAX_SHARD_TARGETS = 18
MAX_CI_CARGO_BUILD_JOBS = 8


def _discover_rust_integration_targets(root: Path) -> dict[str, list[tuple[str, str]]]:
    """Discover integration test targets per coverage service without invoking Cargo."""
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    members = workspace.get("workspace", {}).get("members", [])
    package_dirs: dict[str, Path] = {}
    for member in members:
        manifest_path = root / member / "Cargo.toml"
        if not manifest_path.is_file():
            continue
        manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        pkg = manifest.get("package", {})
        name = pkg.get("name")
        if isinstance(name, str):
            package_dirs[name] = manifest_path.parent

    by_service: dict[str, list[tuple[str, str]]] = {}
    for service, packages in pipeline.INVENTORY["coverage"].items():
        targets: list[tuple[str, str]] = []
        for pkg_name in packages:
            pkg_dir = package_dirs.get(pkg_name)
            if pkg_dir is None:
                continue
            manifest = tomllib.loads((pkg_dir / "Cargo.toml").read_text(encoding="utf-8"))
            explicit = manifest.get("test", [])
            autotests = manifest.get("package", {}).get("autotests", True)
            seen: set[str] = set()
            for entry in explicit:
                if isinstance(entry, dict) and isinstance(entry.get("name"), str):
                    targets.append((pkg_name, entry["name"]))
                    seen.add(entry["name"])
            tests_dir = pkg_dir / "tests"
            if autotests and tests_dir.is_dir():
                for child in sorted(tests_dir.iterdir()):
                    if child.is_file() and child.suffix == ".rs":
                        stem = child.stem
                        if stem not in seen:
                            targets.append((pkg_name, stem))
                            seen.add(stem)
                    elif child.is_dir() and (child / "main.rs").is_file():
                        stem = child.name
                        if stem not in seen:
                            targets.append((pkg_name, stem))
                            seen.add(stem)
        by_service[service] = sorted(targets)
    return by_service


def check_k6_budgets(root: Path = ROOT) -> list[str]:
    import yaml
    import campaign
    import evidence

    violations: list[str] = []
    catalog = evidence.CATALOG

    # 1. Explicit, complete, disjoint shard assignment (no silent catch-all dumping)
    assigned_to: dict[str, list[str]] = {}
    for shard_name, cases in campaign.SHARD_ASSIGNMENTS.items():
        if shard_name not in campaign.SHARDS:
            violations.append(
                f"[k6-shard] SHARD_ASSIGNMENTS contains unknown shard '{shard_name}' not in campaign.SHARDS."
            )
        for case_id in sorted(cases):
            assigned_to.setdefault(case_id, []).append(shard_name)
            if case_id not in catalog:
                violations.append(
                    f"[k6-shard] Stale case '{case_id}' in SHARD_ASSIGNMENTS['{shard_name}'] is absent from catalog.json."
                )

    for case_id, shards in sorted(assigned_to.items()):
        if len(shards) > 1:
            violations.append(
                f"[k6-shard] Case '{case_id}' is assigned to multiple shards: {shards}."
            )

    unassigned = [case_id for case_id in catalog if case_id not in assigned_to]
    if unassigned:
        violations.append(
            f"[k6-shard] Unassigned k6 catalog case(s) {unassigned}: assign every new scenario explicitly in "
            "ops/tests/k6/ci/campaign.py (SHARD_ASSIGNMENTS) and ops/tests/k6/ci/reporting.py."
        )

    # 2. Per-case ceilings (prevent unbounded mega-scenarios)
    for case_id, record in catalog.items():
        timeout = int(record.get("timeout_seconds", 0))
        checks = len(record.get("checks", {}))
        if timeout > K6_MAX_CASE_TIMEOUT_SECONDS:
            violations.append(
                f"[k6-case] Case '{case_id}' timeout_seconds={timeout}s exceeds ceiling "
                f"{K6_MAX_CASE_TIMEOUT_SECONDS}s. Split the scenario into separate k6 cases across shards."
            )
        if checks > K6_MAX_CASE_CHECKS:
            violations.append(
                f"[k6-case] Case '{case_id}' has {checks} checks (ceiling {K6_MAX_CASE_CHECKS}). "
                "Split unrelated assertions into a separate k6 case/shard."
            )

    # 3. Per-shard ceilings
    for shard_name in campaign.SHARDS:
        cases = campaign.shard_cases(catalog, shard_name)
        if not cases:
            violations.append(f"[k6-shard] Shard '{shard_name}' has 0 assigned cases.")
            continue
        timeout_sum = sum(int(catalog[c].get("timeout_seconds", 0)) for c in cases)
        check_sum = sum(len(catalog[c].get("checks", {})) for c in cases)
        if timeout_sum > K6_MAX_SHARD_TIMEOUT_SECONDS:
            violations.append(
                f"[k6-shard] Shard '{shard_name}' timeout budget is {timeout_sum}s > ceiling "
                f"{K6_MAX_SHARD_TIMEOUT_SECONDS}s (cases={cases}). Add or rebalance a shard in "
                "ops/tests/k6/ci/campaign.py, reporting.py, and .github/workflows/k6-e2e.yml."
            )
        if check_sum > K6_MAX_SHARD_CHECKS:
            violations.append(
                f"[k6-shard] Shard '{shard_name}' check count is {check_sum} > ceiling "
                f"{K6_MAX_SHARD_CHECKS} (cases={cases}). Split or rebalance across shards."
            )

    # 4. Workflow alignment & local-daemon packaging guard
    k6_wf = yaml.load((root / ".github/workflows/k6-e2e.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
    wf_shards = k6_wf.get("jobs", {}).get("e2e", {}).get("strategy", {}).get("matrix", {}).get("shard", [])
    if list(wf_shards) != list(campaign.SHARDS):
        violations.append(
            f"[k6-workflow] .github/workflows/k6-e2e.yml matrix.shard={wf_shards} does not match "
            f"campaign.SHARDS={list(campaign.SHARDS)}."
        )
    e2e_steps = k6_wf.get("jobs", {}).get("e2e", {}).get("steps", [])
    pkg_steps = [s.get("run", "") for s in e2e_steps if "ops/tests/k6/ci/package.py" in s.get("run", "")]
    if not pkg_steps or not all("--local-daemon" in cmd for cmd in pkg_steps):
        violations.append(
            "[k6-workflow] .github/workflows/k6-e2e.yml must invoke package.py with --local-daemon "
            "to avoid the 4-minute images.tar.gz serialize/reload roundtrip on same-VM shards."
        )
    return violations


def check_rust_coverage_budgets(root: Path = ROOT) -> list[str]:
    violations: list[str] = []
    targets_by_service = _discover_rust_integration_targets(root)
    for service, targets in sorted(targets_by_service.items()):
        shard_count = pipeline.GROUPS[service][1]
        for idx in range(shard_count):
            assigned = pipeline.lpt_partition(targets, shard_count, idx)
            weight = sum(pipeline.target_weight(item) for item in assigned)
            if weight > RUST_MAX_SHARD_WEIGHT:
                violations.append(
                    f"[rust-shard] Service '{service}' shard {idx}/{shard_count} has LPT weight "
                    f"{weight} > ceiling {RUST_MAX_SHARD_WEIGHT} ({len(assigned)} targets). "
                    "Increase shard count in ops/ci/pipeline.py (GROUPS) or calibrate TARGET_WEIGHTS."
                )
            if len(assigned) > RUST_MAX_SHARD_TARGETS:
                violations.append(
                    f"[rust-shard] Service '{service}' shard {idx}/{shard_count} has {len(assigned)} "
                    f"targets > ceiling {RUST_MAX_SHARD_TARGETS}. Increase shard count in GROUPS."
                )
    return violations


def check_web_shards(jobs: dict) -> list[str]:
    """Keep Playwright split across independent runners. The runner checks actual test counts."""
    browser = jobs.get("web-e2e", {})
    strategy = browser.get("strategy", {})
    matrix = strategy.get("matrix", {})
    shards = matrix.get("shard", [])
    violations = []
    if (set(matrix) != {"shard"} or not isinstance(shards, list) or len(shards) < 2
            or shards != [str(i + 1) for i in range(len(shards))]):
        violations.append("[web-shard] Expected one Playwright matrix numbered 1..N without gaps or duplicates.")
    if browser.get("needs") != ["plan"] or "max-parallel" in strategy or strategy.get("fail-fast") != "false":
        violations.append("[web-shard] Run all Playwright shards independently after plan, with fail-fast disabled.")
    if "web-e2e" not in jobs.get("web-coverage", {}).get("needs", []):
        violations.append("[web-shard] Web coverage must wait for all Playwright shards.")
    if any("test:login" in step.get("run", "") for step in jobs.get("web", {}).get("steps", [])):
        violations.append("[web-shard] The Envoy smoke job must not rerun the complete Playwright suite.")
    return violations


def check_ci_workflow_invariants(root: Path = ROOT) -> list[str]:
    import yaml

    violations: list[str] = []
    ci = yaml.load((root / ".github/workflows/ci.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
    cov = yaml.load((root / ".github/workflows/ci-coverage.yml").read_text(encoding="utf-8"), Loader=yaml.BaseLoader)

    for label, doc in (("ci.yml", ci), ("ci-coverage.yml", cov)):
        raw_jobs = doc.get("env", {}).get("CARGO_BUILD_JOBS")
        if not (isinstance(raw_jobs, str) and raw_jobs.isdecimal() and 1 <= int(raw_jobs) <= MAX_CI_CARGO_BUILD_JOBS):
            violations.append(
                f"[ci-workflow] {label} must set env.CARGO_BUILD_JOBS to 1..{MAX_CI_CARGO_BUILD_JOBS} "
                f"(got {raw_jobs!r}) to prevent 24-job oversubscription on 4-vCPU Linux runners."
            )

    if "plan" in cov.get("jobs", {}):
        violations.append(
            "[ci-workflow] ci-coverage.yml must not reintroduce a jobs.plan sub-VM; emit shard matrices from root plan."
        )

    ci_jobs = ci.get("jobs", {})
    violations.extend(check_web_shards(ci_jobs))
    forbidden_deps = {"fmt"} | set(pipeline.BUILD_JOBS.values())
    for job_id in ("clippy", "ext-authz-unit", "apparatus-p0", *pipeline.INTEGRATION_JOBS.values()):
        job = ci_jobs.get(job_id)
        if not isinstance(job, dict):
            continue
        needs = job.get("needs", [])
        needs_set = {needs} if isinstance(needs, str) else set(needs)
        bad = sorted(needs_set & forbidden_deps)
        if bad:
            violations.append(
                f"[ci-workflow] ci.yml job '{job_id}' must not wait on {bad}; keep the DAG flat after plan."
            )

    clippy_steps = ci_jobs.get("clippy", {}).get("steps", [])
    if not any("clippy-acquire-base" in step.get("run", "") for step in clippy_steps):
        violations.append(
            "[ci-workflow] ci.yml job 'clippy' must retain attested base.sha reuse (reports.py clippy-acquire-base)."
        )
    return violations


def run_all(root: Path = ROOT) -> list[str]:
    return [
        *check_k6_budgets(root),
        *check_rust_coverage_budgets(root),
        *check_ci_workflow_invariants(root),
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--rust-only", action="store_true",
                        help="Check only Rust coverage shard budgets (stdlib-only, no PyYAML required)")
    args = parser.parse_args()
    root = args.root.resolve()
    violations = check_rust_coverage_budgets(root) if args.rust_only else run_all(root)
    if violations:
        print(f"CI budget check FAILED ({len(violations)} violation(s)):")
        for item in violations:
            print(f"  - {item}")
        return 1
    if args.rust_only:
        print("CI Rust coverage shard budget check passed.")
        return 0
    import campaign
    import evidence
    k6_summary = ", ".join(
        f"{s}={sum(evidence.CATALOG[c]['timeout_seconds'] for c in campaign.shard_cases(evidence.CATALOG, s))}s"
        f"/{sum(len(evidence.CATALOG[c]['checks']) for c in campaign.shard_cases(evidence.CATALOG, s))}chk"
        for s in campaign.SHARDS
    )
    print(f"CI budget check passed ({len(campaign.SHARDS)} k6 shards: {k6_summary}).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
