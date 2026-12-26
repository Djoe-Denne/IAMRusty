"""Conservative CI selection and complete, disjoint Cargo test-target partitions."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
# These are workflow identities, not executable input supplied by a PR.
GROUPS = {
    "iam": ("services/IAMRusty", 5),
    "telegraph": ("services/Telegraph", 4),
    "hive": ("services/Hive", 3),
    "manifesto": ("services/Manifesto", 4),
    "lazaret": ("services/Lazaret", 2),
    "oauth": ("services/OAuthConnect", 1),
    "work-connect": ("services/WorkConnect", 1),
    "sentinel-sync": ("workers/sentinel-sync", 1),
    "ext-authz": ("workers/ext-authz", 1),
    "operator": ("workers/apparatus-operator", 1),
    "monolith": ("runtime/monolith", 1),
    "readiness": ("crates/readiness", 1),
    "shared": ("crates", 1),
}
FEATURES = {
    "shared": [
        "apparatus-contracts/test-harness",
        "authorization-journal/writer",
        "authorization-journal/private-http",
        "authorization-journal/redis-wake",
        "idp-connect-contract/server",
        "security-invariants/http",
        "security-invariants/wif",
    ]
}
TRANSIT_TARGETS = {
    "hive": ("hive-service", "organization_custody"),
    "iam": ("iam-service", "auth_password_authority"),
}
SHA = re.compile(r"[a-f0-9]{40}")
INVENTORY_PATH = ROOT / ".github/ci/inventory.json"
INVENTORY = json.loads(INVENTORY_PATH.read_text(encoding="utf-8"))
BUILD_JOBS = {
    "iam": "build-iam", "telegraph": "build-telegraph", "hive": "build-hive",
    "manifesto": "build-manifesto", "monolith": "build-monolith", "oauth": "build-oauth",
    "work-connect": "build-work-connect",
    "sentinel-sync": "build-sentinel", "ext-authz": "build-ext-authz",
}
K6_PRODUCER_BUILDS = frozenset(("iam", "oauth", "ext-authz", "monolith"))
INTEGRATION_JOBS = {
    "iam": "test-iam", "telegraph": "test-telegraph", "hive": "test-hive",
    "manifesto": "test-manifesto", "sentinel-sync": "test-sentinel",
    "oauth": "test-oauth", "work-connect": "test-work-connect",
    "readiness": "test-readiness", "shared": "test-shared", "ext-authz": "ext-authz-unit",
}


def execution_scope(mode, *, builds=(), integration=(), web=None):
    builds, integration = set(builds), set(integration)
    if mode == "full":
        builds = builds if builds else set(BUILD_JOBS)
        if builds not in (set(BUILD_JOBS), set(K6_PRODUCER_BUILDS)):
            raise ValueError("Full execution scope requires complete or k6-producer builds")
        integration = set(INTEGRATION_JOBS)
        web_enabled = True if web is None else bool(web)
        if not web_enabled:
            raise ValueError("Full execution scope requires Web smoke")
    elif mode == "docs":
        if builds or integration or web:
            raise ValueError("Documentation-only scope cannot enable builds, suites or Web")
        web_enabled = False
    elif mode == "services":
        web_enabled = bool(web)
    else:
        raise ValueError("Unknown CI execution mode")
    if not builds <= BUILD_JOBS.keys() or not integration <= INTEGRATION_JOBS.keys():
        raise ValueError("Unrecognized build or integration group")
    coverage = sorted(integration & INVENTORY["coverage"].keys())
    if mode == "services" and (
            not coverage or not (builds & INTEGRATION_JOBS.keys()) <= integration
    ):
        raise ValueError("Service selection must cover selected builds and include coverage")
    return {
        "mode": mode, "full": mode == "full", "web": web_enabled,
        "build": {group: group in builds for group in BUILD_JOBS},
        "integration": {group: group in integration for group in INTEGRATION_JOBS},
        "coverage": coverage, "has_coverage": bool(coverage),
    }


def parse_execution_scope(raw):
    plan = json.loads(raw)
    if not isinstance(plan, dict) or not all(isinstance(plan.get(k), dict)
                                             for k in ("build", "integration")):
        raise ValueError("Invalid CI execution scope")
    if any(type(plan.get(flag)) is not bool for flag in ("full", "web", "has_coverage")):
        raise ValueError("Inconsistent CI execution scope")
    canonical = execution_scope(
        plan.get("mode"),
        builds=(k for k, enabled in plan["build"].items() if enabled is True),
        integration=(k for k, enabled in plan["integration"].items() if enabled is True),
        web=plan.get("web"),
    )
    if (plan != canonical or any(type(value) is not bool
                                 for k in ("build", "integration") for value in plan[k].values())):
        raise ValueError("Inconsistent CI execution scope")
    return canonical


def metadata(root=ROOT):
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root, capture_output=True, text=True, check=True,
    )
    return json.loads(result.stdout)


def relative_manifest(package, root):
    return Path(package["manifest_path"]).resolve().relative_to(Path(root).resolve())


def owner(path):
    normalized = path.replace("\\", "/")
    for group, (prefix, _) in GROUPS.items():
        if normalized == prefix or normalized.startswith(prefix + "/"):
            return group
    return None


def packages_for(data, group, root=ROOT):
    if group not in GROUPS:
        raise ValueError("Unknown CI service")
    return sorted(
        [p for p in data["packages"] if owner(relative_manifest(p, root).as_posix()) == group],
        key=lambda p: p["name"],
    )


def coverage_packages(data, group, root=ROOT):
    names = INVENTORY["coverage"].get(group, [])
    packages = {p["name"]: p for p in packages_for(data, group, root)}
    if not set(names).issubset(packages):
        raise ValueError("Coverage inventory names a missing or foreign package")
    return [packages[name] for name in names]


def validate_inventory(data, root=ROOT):
    """An unregistered workspace package must fail CI, never disappear silently."""
    registered = {
        name: group for group, names in INVENTORY["packages"].items() for name in names
    }
    actual = set()
    for package in data["packages"]:
        name = package["name"]
        group = owner(relative_manifest(package, root).as_posix())
        if name not in registered or registered[name] != group or name in actual:
            raise ValueError(
                f"Unregistered CI package: {name} ({relative_manifest(package, root)}). "
                "Check GROUPS in ops/ci/pipeline.py and packages in .github/ci/inventory.json."
            )
        actual.add(name)
    if actual != set(registered):
        raise ValueError("Registered CI package missing from Cargo metadata: "
                         + ", ".join(sorted(set(registered) - actual)))
    for group in GROUPS:
        if not packages_for(data, group, root):
            raise ValueError(f"Empty CI service inventory: {group}")
    for group in INVENTORY["coverage"]:
        coverage_packages(data, group, root)


def selected_groups(paths, data, *, event, root=ROOT):
    """Master/push is complete; PR selection follows conservative reverse path edges."""
    if event != "pull_request" or not paths:
        return set(GROUPS)
    packages = data["packages"]
    directories = {
        Path(p["manifest_path"]).resolve().parent: p["name"] for p in packages
    }
    by_name = {p["name"]: p for p in packages}
    changed = set()
    for path in paths:
        if path.endswith(("Cargo.toml", "Cargo.lock")):
            return set(GROUPS)
        # Only ordinary documentation is allowed to skip Rust qualification.
        if (path == "README.md" or path.startswith("docs/")) and path.endswith(".md"):
            continue
        group = owner(path)
        if group is None:
            return set(GROUPS)
        if group == "shared":
            return set(GROUPS)
        changed.update(p["name"] for p in packages_for(data, group, root))
    affected = set(changed)
    while True:
        previous = len(affected)
        for package in packages:
            for dependency in package.get("dependencies", []):
                dep_path = dependency.get("path")
                dependency_name = directories.get(Path(dep_path).resolve()) if dep_path else None
                if dependency_name in affected:
                    affected.add(package["name"])
        if len(affected) == previous:
            break
    groups = {
        owner(relative_manifest(by_name[name], root).as_posix()) for name in affected
    }
    while True:
        expanded = groups | {
            consumer for group in groups
            for consumer in INVENTORY["runtime_consumers"].get(group, [])
        }
        if expanded == groups:
            return groups
        groups = expanded


def changed_paths(base, head, root=ROOT):
    if not SHA.fullmatch(base or "") or not SHA.fullmatch(head or ""):
        raise ValueError("Change selection requires two exact commit SHAs")
    # No rename detection: both sides of a rename must contribute to selection.
    result = subprocess.run(
        ["git", "diff", "--no-renames", "--name-only", "-z", base, head, "--"],
        cwd=root, capture_output=True, check=True,
    )
    return [p.decode("utf-8", errors="strict") for p in result.stdout.split(b"\0") if p]


def merge_base(base, head, root=ROOT):
    if not SHA.fullmatch(base or "") or not SHA.fullmatch(head or ""):
        raise ValueError("Change selection requires two exact commit SHAs")
    result = subprocess.run(
        ["git", "merge-base", base, head], cwd=root, capture_output=True, check=True,
    )
    merged = result.stdout.decode("utf-8", errors="strict").strip()
    if not SHA.fullmatch(merged):
        raise ValueError("No merge base for change selection")
    return merged


def enabled_features(package, group):
    result = set(package.get("features", {}).get("default", []))
    for feature in FEATURES.get(group, []):
        package_name, name = feature.split("/", 1)
        if package_name == package["name"]:
            result.add(name)
    while True:
        expanded = result | {
            child for feature in result
            for child in package.get("features", {}).get(feature, [])
            if ":" not in child and "/" not in child
        }
        if expanded == result:
            return result
        result = expanded


def test_targets(data, group, root=ROOT):
    targets = []
    for package in coverage_packages(data, group, root):
        enabled = enabled_features(package, group)
        for target in package["targets"]:
            if "test" not in target["kind"] or not target.get("test", True):
                continue
            if not set(target.get("required-features", [])).issubset(enabled):
                continue
            targets.append((package["name"], target["name"]))
    return sorted(targets)


def partition(targets, count, index):
    if count < 1 or not 0 <= index < count:
        raise ValueError("Invalid test partition")
    return [
        item for item in targets
        if int.from_bytes(hashlib.sha256("\0".join(item).encode()).digest()[:8], "big") % count == index
    ]


TARGET_WEIGHTS = {
    ("iam-service", "auth_totp"): 160,
    ("iam-service", "auth_password_reset"): 105,
    ("iam-service", "browser_session"): 65,
    ("iam-service", "auth_complete_registration"): 55,
    ("iam-service", "auth_email_password"): 50,
    ("iam-service", "outbox_tests"): 45,
    ("iam-service", "work_connection_writer"): 43,
    ("iam-service", "oauth_cleanup_lifecycle"): 40,
    ("iam-service", "signing_admission"): 38,
    ("iam-service", "auth_transactions_postgres"): 36,
    ("iam-service", "profile_email_verification"): 35,
    ("iam-service", "sqs_event_routing_tests"): 30,
    ("iam-service", "app_cleanup_supervision"): 22,
    ("iam-service", "auth_resend_verification"): 18,
    ("iam-service", "user"): 16,
    ("iam-service", "browser_recovery_race"): 15,
    ("telegraph-service", "notification_created_routing_test"): 80,
    ("telegraph-service", "user_email_verified_event_test"): 65,
    ("telegraph-service", "user_signup_event_test"): 60,
    ("telegraph-service", "password_reset_requested_event_test"): 55,
    ("telegraph-service", "profile_email_verification_event_test"): 50,
    ("telegraph-service", "event_consumer_resilience_test"): 48,
    ("telegraph-service", "outbox_runtime_tests"): 45,
    ("telegraph-service", "outbox_tests"): 40,
    ("telegraph-service", "notification_http_endpoints_test"): 38,
    ("telegraph-service", "notification_business_logic_test"): 35,
    ("telegraph-service", "notification_error_scenarios_test"): 35,
}


def target_weight(item):
    if item in TARGET_WEIGHTS:
        return TARGET_WEIGHTS[item]
    package, name = item
    if name == "common":
        return 1
    if package.endswith("-service") or package in ("sentinel-sync", "ext-authz", "oodhive-monolith"):
        return 25
    if package.endswith("-infra"):
        return 8
    return 3


def lpt_partition(targets, count, index):
    """Deterministic Longest-Processing-Time greedy bin-packing across shards."""
    if count < 1 or not 0 <= index < count:
        raise ValueError("Invalid test partition")
    if count == 1:
        return sorted(targets)
    bins = [[] for _ in range(count)]
    loads = [0] * count
    ordered = sorted(
        targets,
        key=lambda item: (
            -target_weight(item),
            int.from_bytes(hashlib.sha256("\0".join(item).encode()).digest()[:8], "big"),
            item,
        ),
    )
    for item in ordered:
        chosen = min(range(count), key=lambda shard: (loads[shard], len(bins[shard]), shard))
        bins[chosen].append(item)
        loads[chosen] += target_weight(item)
    return sorted(bins[index])


def test_partition(targets, group, index):
    """Balance whole-target integration shards deterministically by execution weight."""
    return lpt_partition(targets, GROUPS[group][1], index)


def coverage_features(group, packages):
    """A per-package Cargo invocation cannot enable an unrelated member's features."""
    available = {package["name"] for package in packages}
    for package in packages:
        available.update(dep.get("rename") or dep["name"] for dep in package.get("dependencies", []))
    features = [f for f in FEATURES.get(group, []) if f.split("/", 1)[0] in available]
    return ["--features", ",".join(features)] if features else []


def coverage_commands(data, group, lane, shard, root=ROOT):
    packages = coverage_packages(data, group, root)
    common = ["cargo", "llvm-cov", "--locked", "--no-report", "--no-fail-fast"]
    if lane == "unit":
        if shard != 0:
            raise ValueError("Unit coverage has exactly one partition")
        eligible = [
            p for p in packages
            if any(t["kind"][0] in ("lib", "bin", "proc-macro") and t.get("test", True)
                   for t in p["targets"])
        ]
        if not eligible:
            return []
        args = [arg for p in eligible for arg in ("--package", p["name"])]
        return [[*common, *args, *coverage_features(group, eligible), "--lib", "--bins"]]
    if lane != "tests":
        raise ValueError("Unknown coverage lane")
    all_targets = test_targets(data, group, root)
    defined_by_pkg = {}
    for pkg_name, target_name in all_targets:
        defined_by_pkg.setdefault(pkg_name, set()).add(target_name)
    selected = test_partition(all_targets, group, shard)
    # LPT can move the provider test between shards. Keep its opt-in flags
    # local to the exact package/target pair, including for name collisions.
    transit = TRANSIT_TARGETS.get(group)
    selected_set = set(selected) - {transit}
    isolated = []
    batches = []
    for package in packages:
        pkg_name = package["name"]
        if transit in selected and transit[0] == pkg_name:
            isolated.append([*common, "--package", pkg_name, *coverage_features(group, [package]),
                             "--test", transit[1], "--", "--include-ignored"])
        names = [name for pkg, name in selected if pkg == pkg_name and (pkg, name) in selected_set]
        if not names:
            continue
        feat = tuple(coverage_features(group, [package]))
        placed = False
        for batch in batches:
            if batch["feat"] != feat:
                continue
            candidate_pkgs = [*batch["pkgs"], pkg_name]
            candidate_names = batch["names"] | set(names)
            if all(
                (p_chk, t_chk) in selected_set
                for p_chk in candidate_pkgs
                for t_chk in candidate_names
                if t_chk in defined_by_pkg.get(p_chk, ())
            ):
                batch["pkgs"].append(pkg_name)
                batch["ordered_names"].extend(n for n in names if n not in batch["names"])
                batch["names"].update(names)
                placed = True
                break
        if not placed:
            batches.append({
                "feat": feat,
                "pkgs": [pkg_name],
                "ordered_names": list(names),
                "names": set(names),
            })
    return isolated + [
        [
            *common,
            *[arg for p in batch["pkgs"] for arg in ("--package", p)],
            *batch["feat"],
            *[arg for name in batch["ordered_names"] for arg in ("--test", name)],
        ]
        for batch in batches
    ]


def target_assignment(data, group, lane, shard, root=ROOT):
    if lane == "tests":
        return [
            f"{package}|test|{target}"
            for package, target in test_partition(test_targets(data, group, root), group, shard)
        ]
    if lane != "unit" or shard != 0:
        raise ValueError("Invalid coverage assignment")
    return sorted(
        f"{p['name']}|{t['kind'][0]}|{t['name']}"
        for p in coverage_packages(data, group, root)
        for t in p["targets"]
        if t["kind"][0] in ("lib", "bin", "proc-macro") and t.get("test", True)
        and set(t.get("required-features", [])).issubset(enabled_features(p, group))
    )


def evidence_identity(environment=os.environ, *, producer_attempt=None):
    values = {name: environment.get(name, "") for name in
              ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")}
    if not SHA.fullmatch(values["GITHUB_SHA"]) or any(
        not re.fullmatch(r"[1-9][0-9]*", values[name])
        for name in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")
    ):
        raise ValueError("Coverage requires exact source/run/attempt identity")
    if producer_attempt is not None:
        if (not re.fullmatch(r"[1-9][0-9]*", producer_attempt)
                or int(producer_attempt) > int(values["GITHUB_RUN_ATTEMPT"])):
            raise ValueError("Invalid producer attempt for this CI run")
        values["GITHUB_RUN_ATTEMPT"] = producer_attempt
    return values


def run_coverage(data, group, lane, shard, output, root=ROOT, run=subprocess.run,
                 environment=os.environ):
    """Collect all selected results and preserve any test/report failure."""
    commands = coverage_commands(data, group, lane, shard, root)
    if not commands:
        raise ValueError("Empty coverage partition must not produce a passing report")
    identity = evidence_identity(environment)
    scope = environment.get("CI_COVERAGE_SCOPE", "")
    if scope not in ("full", "partial"):
        raise ValueError("Coverage scope must be explicit")
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists() or output.with_suffix(".json").exists():
        raise ValueError("Refusing stale coverage output")
    status = 0
    for command in commands:
        result = run(command, cwd=root, check=False)
        status = status or result.returncode
    report = run(
        ["cargo", "llvm-cov", "report", "--lcov", "--output-path", str(output)],
        cwd=root, check=False,
    )
    receipt = {
        "schema": "aiforall.ci-coverage/v1", "identity": identity, "scope": scope,
        "inventory_sha256": hashlib.sha256(INVENTORY_PATH.read_bytes()).hexdigest(),
        "toolchain_sha256": hashlib.sha256((Path(root) / "rust-toolchain.toml").read_bytes()).hexdigest(),
        "service": group, "lane": lane, "shard": shard,
        "features": FEATURES.get(group, []),
        "targets": target_assignment(data, group, lane, shard, root),
        "test_status": status, "report_status": report.returncode,
        "report": output.name,
        "report_sha256": hashlib.sha256(output.read_bytes()).hexdigest() if output.is_file() else None,
    }
    output.with_suffix(".json").write_text(json.dumps(receipt, sort_keys=True), encoding="utf-8")
    return status or report.returncode


def matrix_for(data, group, root=ROOT):
    rows = []
    if coverage_commands(data, group, "unit", 0, root):
        rows.append({"lane": "unit", "shard": 0})
    targets = test_targets(data, group, root)
    for index in range(GROUPS[group][1]):
        selected = test_partition(targets, group, index)
        if selected:
            row = {"lane": "tests", "shard": index}
            if TRANSIT_TARGETS.get(group) in selected:
                row["transit"] = True
            rows.append(row)
    return {"include": rows}


def matrices_for_scope(data, scope, root=ROOT):
    if scope["mode"] == "docs":
        return {group: {"include": []} for group in INVENTORY["coverage"]}
    selected = set(scope["coverage"])
    return {
        group: matrix_for(data, group, root) if group in selected else {"include": []}
        for group in INVENTORY["coverage"]
    }


def coverage_inputs(directory, expected, identity, job_pages):
    """Select each partition's latest actual job execution for this run."""
    partitions = {(group, lane, str(shard)): (group, lane, shard) for group, lane, shard in expected}
    history = {}
    current_attempt = int(identity["GITHUB_RUN_ATTEMPT"])
    for page in job_pages:
        for job in page["jobs"]:
            name, *partition = job["name"].rsplit(" / ", 3)
            if not name.startswith("Coverage (") or tuple(partition) not in partitions:
                continue
            key = partitions[tuple(partition)]
            attempt = job["run_attempt"]
            if (job["run_id"] != int(identity["GITHUB_RUN_ID"])
                    or type(attempt) is not int or not 1 <= attempt <= current_attempt):
                raise ValueError(f"Foreign coverage job for {key}")
            executions = history.setdefault(key, {})
            if attempt in executions:
                raise ValueError(f"Ambiguous coverage jobs for {key} in attempt {attempt}")
            executions[attempt] = job
    inputs = []
    for key in expected:
        executions = history.get(key, {})
        if not executions:
            raise ValueError(f"No completed coverage job for {key}")
        job = executions[max(executions)]
        if job["status"] != "completed" or job["conclusion"] not in ("success", "failure"):
            raise ValueError(f"No completed coverage job for {key}")
        # GitHub gives retained jobs a new ID and attempt. Their copied
        # execution finished before the new job record was created.
        if job["completed_at"] < job["created_at"]:
            execution_fields = ("started_at", "completed_at", "runner_id", "status", "conclusion")
            originals = [record for record in executions.values()
                         if record["created_at"] <= record["started_at"]
                         and all(record[field] == job[field] for field in execution_fields)]
            if len(originals) != 1:
                raise ValueError(f"Cannot identify original execution for retained coverage job {key}")
            job = originals[0]
        attempt = job["run_attempt"]
        if attempt != current_attempt and job["conclusion"] != "success":
            raise ValueError(f"Cannot inherit unsuccessful coverage job for {key} in attempt {attempt}")
        name = "lcov-" + "-".join(map(str, key))
        artifact = directory / f"{name}-a{attempt}"
        if (not artifact.is_dir() or artifact.is_symlink()
                or {path.name for path in artifact.iterdir()} != {f"{name}.json", f"{name}.info"}):
            raise ValueError(f"Missing or incomplete coverage artifact {artifact.name!r}")
        producer = {**identity, "GITHUB_RUN_ATTEMPT": str(attempt)}
        inputs.append((artifact / f"{name}.json", key, producer, job["conclusion"]))
    return inputs


def _validated_reports(data, directory, *, identity, root=ROOT, allow_failed_tests=False,
                       pr_groups=None, job_pages=None):
    directory = Path(directory)
    expected = {
        (group, row["lane"], row["shard"]): target_assignment(
            data, group, row["lane"], row["shard"], root)
        for group in coverage_scope(pr_groups)
        for row in matrix_for(data, group, root)["include"]
    }
    found, reports, targets, receipts = set(), [], set(), []
    inventory_sha = hashlib.sha256(INVENTORY_PATH.read_bytes()).hexdigest()
    toolchain_sha = hashlib.sha256((Path(root) / "rust-toolchain.toml").read_bytes()).hexdigest()
    inputs = ([(path, None, identity, None) for path in sorted(directory.glob("*.json"))]
              if job_pages is None else coverage_inputs(directory, expected, identity, job_pages))
    for path, expected_key, producer, conclusion in inputs:
        if not path.is_file() or path.is_symlink():
            raise ValueError(f"Invalid coverage receipt path {path.name!r}")
        receipt = json.loads(path.read_text(encoding="utf-8"))
        key = (receipt.get("service"), receipt.get("lane"), receipt.get("shard"))
        assigned = receipt.get("targets", [])
        if key not in expected or key in found or (expected_key is not None and key != expected_key):
            raise ValueError(f"Unexpected or duplicate coverage partition in {path.name!r}")
        required = {
            "schema": "aiforall.ci-coverage/v1",
            "scope": "full" if pr_groups is None else "partial", "identity": producer,
            "inventory_sha256": inventory_sha, "toolchain_sha256": toolchain_sha,
            "features": FEATURES.get(key[0], []), "targets": expected[key],
            "report_status": 0,
        }
        if not allow_failed_tests or conclusion == "success":
            required["test_status"] = 0
        mismatches = [field for field, value in required.items() if receipt.get(field) != value]
        for field in ("test_status", "report_status"):
            if type(receipt.get(field)) is not int and field not in mismatches:
                mismatches.append(field)
        if mismatches:
            outcomes = ""
            if {"test_status", "report_status"}.intersection(mismatches):
                statuses = {
                    field: value if type(value) is int else "invalid"
                    for field in ("test_status", "report_status")
                    for value in (receipt.get(field),)
                }
                outcomes = (f" (test_status={statuses['test_status']}, "
                            f"report_status={statuses['report_status']})")
            raise ValueError(
                f"Rejected coverage receipt {path.name!r}: {', '.join(mismatches)}{outcomes}"
            )
        name = receipt.get("report")
        if not isinstance(name, str) or Path(name).name != name or not name.endswith(".info"):
            raise ValueError("Invalid coverage report path")
        report = path.parent / name
        if (not report.is_file() or report.is_symlink()
                or (expected_key is not None and name != path.with_suffix(".info").name)
                or report.stat().st_size == 0
                or hashlib.sha256(report.read_bytes()).hexdigest() != receipt.get("report_sha256")):
            raise ValueError("Missing or corrupted coverage report")
        if targets.intersection(assigned):
            raise ValueError("Coverage targets executed in multiple partitions")
        targets.update(assigned)
        found.add(key)
        reports.append(report)
        receipts.append({**receipt, "producer_attempt": int(producer["GITHUB_RUN_ATTEMPT"]),
                         "job_conclusion": conclusion or ("failure" if receipt["test_status"] else "success")})
    if found != set(expected) or (job_pages is None and set(directory.glob("*.info")) != set(reports)):
        raise ValueError("Incomplete or unexpected coverage report set")
    return reports, receipts


def validate_reports(data, directory, *, identity, root=ROOT):
    """Admit authoritative input only; diagnostic aggregation is a separate path."""
    return _validated_reports(data, directory, identity=identity, root=root)[0]


def coverage_scope(pr_groups):
    if pr_groups is None:
        return INVENTORY["coverage"]
    if (not pr_groups or len(pr_groups) != len(set(pr_groups))
            or not set(pr_groups) <= INVENTORY["coverage"].keys()):
        raise ValueError("Invalid PR coverage groups")
    return pr_groups


def aggregate_coverage(data, directory, output_directory, *, identity, root=ROOT,
                       run=subprocess.run, pr_groups=None, job_pages=None):
    """Merge valid data independently of tests, without qualifying failed execution."""
    reports, receipts = _validated_reports(
        data, directory, identity=identity, root=root, allow_failed_tests=True,
        pr_groups=pr_groups, job_pages=job_pages)
    output_directory = Path(output_directory)
    output_directory.mkdir(parents=True, exist_ok=False)
    diagnostic = output_directory / "diagnostic"
    diagnostic.mkdir()
    output = diagnostic / "diagnostic-lcov.info"
    command = ["lcov", *[arg for report in reports for arg in ("--add-tracefile", str(report))],
               "--output-file", str(output)]
    result = run(command, cwd=root, check=False)
    if result.returncode:
        return result.returncode
    if not output.is_file() or output.is_symlink() or not output.stat().st_size:
        raise ValueError("LCOV did not produce a valid nonempty merged report")
    partitions = sorted(
        [{field: receipt[field] for field in
          ("service", "lane", "shard", "features", "targets", "test_status", "report_status",
           "producer_attempt", "job_conclusion")}
         for receipt in receipts],
        key=lambda row: (row["service"], row["lane"], row["shard"]),
    )
    expected = [{field: row[field] for field in ("service", "lane", "shard")} for row in partitions]
    failed = [{**key, "test_status": row["test_status"], "report_status": row["report_status"]}
              for key, row in zip(expected, partitions)
              if row["test_status"] != 0 or row["job_conclusion"] == "failure"]
    passed = not failed
    authoritative = passed and pr_groups is None
    pr_ready = passed and pr_groups is not None
    summary = {
        "schema": "aiforall.ci-merged-coverage/v1", "identity": identity,
        "inventory_sha256": hashlib.sha256(INVENTORY_PATH.read_bytes()).hexdigest(),
        "toolchain_sha256": hashlib.sha256((Path(root) / "rust-toolchain.toml").read_bytes()).hexdigest(),
        "declared_scope": "full" if pr_groups is None else "partial", "reports_complete": True,
        "expected_partitions": expected, "partitions": partitions,
        "target_count": sum(len(row["targets"]) for row in partitions),
        "all_test_commands_succeeded": passed,
        "execution_completeness": "complete" if passed else "unproven",
        "authoritative": authoritative,
        "reasons": ([] if passed else ["failed_test_commands" if any(row["test_status"] for row in failed)
                                       else "unsuccessful_coverage_job"]),
        "failed_partitions": failed, "report": output.name,
        "report_sha256": hashlib.sha256(output.read_bytes()).hexdigest(),
    }
    if pr_groups is not None:
        summary["pr_groups"] = sorted(pr_groups)
    # Diagnostic receipts always exist, including when test assertions failed.
    (diagnostic / "coverage-summary.json").write_text(json.dumps(summary, sort_keys=True), encoding="utf-8")
    if authoritative or pr_ready:
        canonical = output_directory / ("authoritative" if authoritative else "pr")
        canonical.mkdir()
        shutil.copyfile(output, canonical / "lcov.info")
        (canonical / "coverage-summary.json").write_text(
            json.dumps({**summary, "report": "lcov.info"}, sort_keys=True), encoding="utf-8")
    print("Coverage merged: " + ("authoritative" if authoritative else
          "selected PR suites only" if pr_ready else "diagnostic only; failed test commands, Sonar not qualified"))
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
            stream.write("authoritative=" + str(authoritative).lower() + "\n")
            if pr_groups is not None:
                stream.write("pr_ready=" + str(pr_ready).lower() + "\n")
    return 0


def verify_merged_coverage(directory, *, identity, root=ROOT, pr_groups=None):
    """Verify the trusted aggregation artifact before import, without invoking Cargo."""
    directory = Path(directory)
    summary = json.loads((directory / "coverage-summary.json").read_text(encoding="utf-8"))
    required = {
        "schema": "aiforall.ci-merged-coverage/v1", "identity": identity,
        "inventory_sha256": hashlib.sha256(INVENTORY_PATH.read_bytes()).hexdigest(),
        "toolchain_sha256": hashlib.sha256((Path(root) / "rust-toolchain.toml").read_bytes()).hexdigest(),
        "declared_scope": "full" if pr_groups is None else "partial",
        "reports_complete": True, "authoritative": pr_groups is None,
        "all_test_commands_succeeded": True, "execution_completeness": "complete",
        "reasons": [], "failed_partitions": [], "report": "lcov.info",
    }
    groups = coverage_scope(pr_groups)
    if pr_groups is not None:
        required["pr_groups"] = sorted(groups)
    if not isinstance(summary, dict) or any(summary.get(key) != value for key, value in required.items()):
        raise ValueError("Coverage is foreign, diagnostic, incomplete or not authoritative")
    if (summary.get("authoritative") is not (pr_groups is None)
            or any(summary.get(field) is not True for field in
                   ("reports_complete", "all_test_commands_succeeded"))):
        raise ValueError("Coverage qualification flags must be explicit booleans")
    partitions = summary.get("partitions")
    if not isinstance(partitions, list) or not partitions:
        raise ValueError("Coverage partition evidence is missing")
    keys, targets = [], []
    for row in partitions:
        if (not isinstance(row, dict) or row.get("service") not in groups
                or row.get("lane") not in ("unit", "tests") or type(row.get("shard")) is not int
                or not 0 <= row["shard"] < (1 if row["lane"] == "unit" else GROUPS[row["service"]][1])
                or row.get("features") != FEATURES.get(row["service"], [])
                or type(row.get("producer_attempt")) is not int
                or not 1 <= row["producer_attempt"] <= int(identity["GITHUB_RUN_ATTEMPT"])
                or row.get("job_conclusion") != "success"
                or type(row.get("test_status")) is not int or row["test_status"] != 0
                or type(row.get("report_status")) is not int or row["report_status"] != 0
                or not isinstance(row.get("targets"), list) or not row["targets"]
                or not all(isinstance(target, str) for target in row["targets"])):
            raise ValueError("Invalid or unsuccessful coverage partition evidence")
        keys.append((row["service"], row["lane"], row["shard"]))
        targets.extend(row["targets"])
    expected = [dict(service=service, lane=lane, shard=shard) for service, lane, shard in keys]
    if (summary.get("expected_partitions") != expected or len(keys) != len(set(keys))
            or {key[0] for key in keys} != set(groups)
            or len(targets) != len(set(targets)) or summary.get("target_count") != len(targets)):
        raise ValueError("Incomplete or duplicated merged coverage evidence")
    report = directory / "lcov.info"
    if (not report.is_file() or report.is_symlink() or not report.stat().st_size
            or hashlib.sha256(report.read_bytes()).hexdigest() != summary.get("report_sha256")):
        raise ValueError("Missing or corrupted authoritative coverage report")
    return summary


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("inventory")
    select = commands.add_parser("select")
    select.add_argument("--base", default="")
    select.add_argument("--head", default="")
    select.add_argument("--event", required=True)
    select.add_argument("--selective", action="store_true")
    matrix = commands.add_parser("matrix")
    matrix.add_argument("--service", choices=GROUPS, required=True)
    coverage = commands.add_parser("coverage")
    coverage.add_argument("--service", choices=GROUPS, required=True)
    coverage.add_argument("--lane", choices=("unit", "tests"), required=True)
    coverage.add_argument("--shard", type=int, required=True)
    coverage.add_argument("--output", type=Path, required=True)
    aggregate = commands.add_parser("aggregate")
    aggregate.add_argument("--directory", type=Path, required=True)
    aggregate.add_argument("--output-directory", type=Path, required=True)
    aggregate.add_argument("--jobs", type=Path)
    verify = commands.add_parser("verify-merged")
    verify.add_argument("--directory", type=Path, required=True)
    verify.add_argument("--producer-attempt")
    args = parser.parse_args(argv)
    pr_groups = None
    if args.command in ("aggregate", "verify-merged") and "CI_EXECUTION_SCOPE" in os.environ:
        plan = parse_execution_scope(os.environ["CI_EXECUTION_SCOPE"])
        if plan["mode"] == "services" and os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
            pr_groups = plan["coverage"]
        elif plan["mode"] != "full":
            raise ValueError("Scoped coverage must belong to a service PR")
    if args.command == "verify-merged":
        verify_merged_coverage(args.directory, identity=evidence_identity(producer_attempt=args.producer_attempt),
                               pr_groups=pr_groups)
        return 0
    if args.command == "inventory":
        try:
            data = metadata()
            validate_inventory(data)
        except ValueError as error:
            print(f"CI inventory: {error}", file=sys.stderr)
            return 1
        except subprocess.CalledProcessError as error:
            print(f"Cannot read staged Cargo workspace: {error.stderr.strip()}", file=sys.stderr)
            return 1
        print(f"CI inventory verified: {len(data['packages'])} workspace packages.")
        return 0
    data = metadata()
    validate_inventory(data)
    if args.command == "select":
        try:
            paths = changed_paths(merge_base(args.base, args.head), args.head) if args.selective and args.event == "pull_request" else []
            selected = selected_groups(paths, data, event=args.event) if args.selective else set(GROUPS)
        except (ValueError, subprocess.CalledProcessError, UnicodeError):
            # Missing/shallow history or ambiguous input can only increase work.
            selected = set(GROUPS)
        result = {name: name in selected for name in GROUPS}
        result["full"] = selected == set(GROUPS)
        result["any"] = bool(selected)
        text = json.dumps(result, sort_keys=True, separators=(",", ":"))
        print(text)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
                stream.write("selection=" + text + "\n")
    elif args.command == "matrix":
        text = json.dumps(matrix_for(data, args.service), separators=(",", ":"))
        print(text)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
                stream.write("matrix=" + text + "\n")
    elif args.command == "aggregate":
        return aggregate_coverage(data, args.directory, args.output_directory,
                                  identity=evidence_identity(), pr_groups=pr_groups,
                                  job_pages=json.loads(args.jobs.read_text(encoding="utf-8")) if args.jobs else None)
    else:
        return run_coverage(data, args.service, args.lane, args.shard, args.output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
