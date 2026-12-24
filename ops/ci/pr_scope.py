"""Advisory service selection and same-run PR quality evidence."""

import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import re
import subprocess

from pipeline import (
    INVENTORY, K6_PRODUCER_BUILDS, ROOT, SHA, changed_paths, evidence_identity, execution_scope,
    matrices_for_scope, owner, parse_execution_scope,
)


def git(root, *args):
    return subprocess.run(
        ["git", "--literal-pathspecs", *args], cwd=root, check=True, capture_output=True
    ).stdout


def _is_ancestor(root, ancestor, descendant):
    """True only when git proves ancestry; missing objects are not ancestry."""
    result = subprocess.run(
        ["git", "--literal-pathspecs", "merge-base", "--is-ancestor", ancestor, descendant],
        cwd=root, capture_output=True,
    )
    return result.returncode == 0


def _merge_actual_base(base, head, tested, root=ROOT):
    """Resolve and prove the effective first parent of the tested merge.

    GitHub recomputes the tentative merge from the current base-branch tip, while
    the workflow event carries the base SHA declared for the PR. When the base
    branch advances after that declaration, the first parent therefore differs
    from `base`. Accept only a first parent that descends from the declared base
    (and does not already contain the head), and prove the tested tree is exactly
    the merge of its two parents. Anything else remains an explicit rejection.
    """
    if not all(SHA.fullmatch(sha) for sha in (base, head, tested)):
        raise ValueError("PR scope requires exact base, head and tested SHAs")
    checkout = git(root, "rev-parse", "HEAD").decode("ascii").strip()
    parents = git(root, "rev-list", "--parents", "-n", "1", tested).decode("ascii").split()
    if checkout != tested or len(parents) != 3 or parents[2] != head:
        raise ValueError("PR checkout does not match its declared merge parents")
    actual_base = parents[1]
    if actual_base != base and not _is_ancestor(root, base, actual_base):
        raise ValueError("PR checkout does not match its declared merge parents")
    if _is_ancestor(root, head, actual_base):
        raise ValueError("PR checkout does not match its declared merge parents")
    try:
        merged_tree = git(
            root, "merge-tree", "--write-tree", actual_base, head,
        ).decode("ascii").splitlines()[0].strip()
    except (subprocess.CalledProcessError, UnicodeDecodeError, IndexError):
        raise ValueError("PR checkout does not match its declared merge parents") from None
    tested_tree = git(root, "rev-parse", f"{tested}^{{tree}}").decode("ascii").strip()
    if merged_tree != tested_tree:
        raise ValueError("PR checkout does not match its declared merge parents")
    return actual_base


def pr_paths(base, head, tested, root=ROOT):
    """Bind the selection and line ranges to the actual GitHub PR merge tree.

    The scope is computed against the effective first parent, not the declared
    base: a declared-base diff is neither a superset nor a subset of the merged
    PR contribution once the base branch has moved (a file the PR reverts to its
    declared-base value is invisible in the declared diff). The declared base
    remains the provenance anchor checked by `_merge_actual_base`.
    """
    return changed_paths(_merge_actual_base(base, head, tested, root), tested, root)


INSTRUCTION_DIRECTORIES = frozenset({".agents", ".claude", ".codex", ".cursor", ".opencode"})


def _is_ordinary_markdown(path):
    """True for regular Markdown docs, excluding files that can instruct agents."""
    if not path:
        return False
    parts = path.replace("\\", "/").lower().split("/")
    return not (
        not parts[-1].endswith(".md")
        or parts[-1] in {"agents.md", "claude.md", "gemini.md"}
        or INSTRUCTION_DIRECTORIES.intersection(parts[:-1])
        or (parts[0] == ".github" and
            (parts[-1] == "copilot-instructions.md"
             or (len(parts) > 1 and parts[1] in {"agents", "instructions", "prompts"})))
    )


def _is_scoped_web_path(path):
    """True for Web application/test files that do not alter lockfiles or agent rules."""
    if not path:
        return False
    normalized = path.replace("\\", "/")
    if not normalized.startswith("web/"):
        return False
    lower = normalized.lower()
    if lower in {"web/package.json", "web/package-lock.json"}:
        return False
    if lower.endswith(".md"):
        return _is_ordinary_markdown(normalized)
    return True


def _is_obsidian_doc_path(path):
    """True for regular documentation/vault files under obsidian/, excluding agent instructions."""
    if not path:
        return False
    parts = path.replace("\\", "/").lower().split("/")
    if parts[0] != "obsidian" or len(parts) < 2:
        return False
    if parts[-1] in {"agents.md", "claude.md", "gemini.md"}:
        return False
    if INSTRUCTION_DIRECTORIES.intersection(parts[:-1]):
        return False
    return True


def _is_docs_only_path(path):
    """True for ordinary Markdown docs or Obsidian vault files (.manifest.json, notes, canvas, assets)."""
    return _is_ordinary_markdown(path) or _is_obsidian_doc_path(path)


def _regular_blobs(paths, base, tested, root=ROOT):
    for path in paths:
        entries = [git(root, "ls-tree", "-z", revision, "--", path) for revision in (base, tested)]
        if not any(entries) or any(entry and not entry.startswith(b"100644 blob ") for entry in entries):
            return False
    return True


def docs_only(paths, base, tested, root=ROOT):
    """Allow ordinary Markdown and Obsidian vault files, excluding agent instructions."""
    if not paths or not all(_is_docs_only_path(path) for path in paths):
        return False
    return _regular_blobs(paths, base, tested, root)


def dependency_closure(seeds, edges):
    reached = set(seeds)
    pending = list(seeds)
    while pending:
        for consumer in edges.get(pending.pop(), ()):
            if consumer not in reached:
                reached.add(consumer)
                pending.append(consumer)
    return reached


def shadow_plan(paths, data, root=ROOT):
    """Map changed paths to Cargo build/test closures, Web smoke, and runtime advisories."""
    groups_by_package = {
        pkg: group for group, packages in INVENTORY["packages"].items() for pkg in packages
    }
    directories = {
        Path(pkg["manifest_path"]).resolve().parent: pkg["name"] for pkg in data["packages"]
    }
    normal, test = defaultdict(set), defaultdict(set)
    for pkg in data["packages"]:
        for dep in pkg.get("dependencies", ()):
            upstream = directories.get(Path(dep["path"]).resolve()) if dep.get("path") else None
            if upstream is not None:
                test[upstream].add(pkg["name"])
                if dep.get("kind") != "dev":
                    normal[upstream].add(pkg["name"])

    builds, suites, runtime_advisory = defaultdict(set), defaultdict(set), defaultdict(set)
    suite_groups = set(INVENTORY["coverage"]) | {"ext-authz"}
    web = False

    def full(reason):
        return {
            "full": True, "web": True, "reason": reason,
            "build": {lane: [reason] for lane in sorted(INVENTORY["builds"])},
            "integration": {lane: [reason] for lane in sorted(suite_groups)},
        }

    for path in paths or (None,):
        if path and _is_docs_only_path(path):
            continue
        if path and _is_scoped_web_path(path):
            web = True
            continue
        pkg = None
        is_rust = bool(path and path.endswith(".rs"))
        is_sql = bool(path and path.endswith(".sql"))
        if path and (is_rust or is_sql) and owner(path) not in (None, "shared", "readiness"):
            # Prefer the most specific manifest (a service contains nested crates).
            file = root / path
            package_dir = next((d for d in file.parents if d in directories), None)
            if package_dir and file.parent != package_dir:
                pkg = directories[package_dir]
                kind = file.relative_to(package_dir).parts[0]
                group = groups_by_package[pkg]
                allowed_kinds = ("src", "migrations", "tests") if is_rust else ("src", "migrations")
                if group not in INVENTORY["builds"] or kind not in allowed_kinds:
                    pkg = None
        if pkg is None:
            return full(f"Uncertain or global input: {path or '(no proven diff)'}")
        if kind == "tests":
            if group in suite_groups:
                suites[group].add(f"Test source in {pkg}")
            else:
                return full(f"No declared integration lane for {group}")
            continue

        production = dependency_closure({pkg}, normal)
        affected_builds = {
            lane for lane, roots in INVENTORY["builds"].items() if production.intersection(roots)
        }
        for lane in affected_builds:
            builds[lane].add(f"Build dependency on {pkg}")
        test_consumers = {groups_by_package[p] for p in dependency_closure({pkg}, test)}
        runtime = dependency_closure(
            test_consumers | affected_builds, INVENTORY["runtime_consumers"]
        )
        for lane in (test_consumers | affected_builds) & suite_groups:
            suites[lane].add(f"Build or test dependency on {pkg}")
        for lane in (runtime - test_consumers - affected_builds) & suite_groups:
            runtime_advisory[lane].add(f"Conservative runtime dependency on {group}")

    result = {
        "full": set(builds) == set(INVENTORY["builds"]) and set(suites) == suite_groups,
        "web": web,
        "build": {group: sorted(reasons) for group, reasons in sorted(builds.items())},
        "integration": {group: sorted(reasons) for group, reasons in sorted(suites.items())},
    }
    if runtime_advisory:
        result["runtime_advisory"] = {
            group: sorted(reasons) for group, reasons in sorted(runtime_advisory.items())
        }
    return result


def pr_full_scope():
    """On PRs, build-monolith already compiles companion binaries; build only k6 bundle producers."""
    return execution_scope("full", builds=K6_PRODUCER_BUILDS)


def service_scope(paths, base, tested, data, root=ROOT, *, pr_builds_only=True):
    """Prune known Rust, SQL, Web and regular Markdown paths; unproven inputs run full baseline."""
    fallback = pr_full_scope if pr_builds_only else lambda: execution_scope("full")
    if not paths or not _regular_blobs(paths, base, tested, root):
        return fallback()
    plan = shadow_plan(paths, data, root)
    if plan["full"]:
        return fallback()
    suites = set(plan["integration"])
    web = bool(plan.get("web"))
    if web and not (suites & INVENTORY["coverage"].keys()):
        # Anchor Web-only PRs with the 1-shard readiness unit lane so merge-coverage and Sonar evaluate Web gates.
        suites.add("readiness")
    if not (suites & INVENTORY["coverage"].keys()):
        return fallback()
    builds = set(plan["build"]) & K6_PRODUCER_BUILDS if pr_builds_only else set(plan["build"])
    return execution_scope("services", builds=builds, integration=suites, web=web)


def write_outputs(**values):
    if filename := os.environ.get("GITHUB_OUTPUT"):
        with open(filename, "a", encoding="utf-8") as outputs:
            for name, value in values.items():
                outputs.write(f"{name}={json.dumps(value, separators=(',', ':'))}\n")


HUNK = re.compile(rb"^@@ -[0-9]+(?:,[0-9]+)? \+([0-9]+)(?:,([0-9]+))? @@")


def changed_rust_ranges(base, tested, paths, root=ROOT):
    ranges = {}
    for path in (p for p in paths if p.endswith(".rs")):
        diff = git(root, "diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--no-color",
                   "--unified=0", base, tested, "--", path)
        spans = []
        for line in diff.split(b"\n"):
            match = HUNK.match(line)
            if match:
                start, count = int(match[1]), int(match[2] or b"1")
                if count:
                    spans.append((start, start + count - 1))
        if spans:
            ranges[path] = spans
    return ranges


def project_path(raw, root, manifest=None):
    if not isinstance(raw, str) or not raw:
        return ()
    path = Path(raw)
    candidates = [root / path]
    if not path.is_absolute() and isinstance(manifest, str):
        candidates.append((root / manifest).parent / path)
        manifest_path = Path(manifest)
        if manifest_path.is_absolute():
            try:
                rel_manifest = manifest_path.resolve().relative_to(ROOT.resolve())
                candidates.append((root / rel_manifest).parent / path)
            except (OSError, RuntimeError, ValueError):
                pass
    result = []
    for candidate in candidates:
        try:
            result.append(candidate.resolve().relative_to(root).as_posix())
        except (OSError, RuntimeError, ValueError):
            continue
    return tuple(dict.fromkeys(result))


def filter_clippy(lines, ranges, root=ROOT):
    """Keep original Cargo records only for warnings anchored in the PR diff."""
    for line in lines:
        record = json.loads(line)
        if record.get("reason") != "compiler-message":
            continue
        message = record["message"]
        code = message.get("code") or {}
        if message.get("level") != "warning" or not code.get("code", "").startswith("clippy::"):
            continue
        for span in message.get("spans", ()):
            if not span.get("is_primary"):
                continue
            paths = project_path(span.get("file_name"), root, record.get("manifest_path"))
            # Do not choose the package-relative interpretation just because it
            # hits the diff if there is an actual workspace-relative source.
            path = next((p for p in paths if (root / p).is_file()), None)
            if any(span["line_start"] <= end and span["line_end"] >= start
                   for start, end in ranges.get(path, ())):
                yield line
                break


def patch_coverage(lines, ranges, root=ROOT):
    """Count observed instrumented lines, not a percentage over unknown lines."""
    hits = defaultdict(dict)
    path = None
    for line in lines:
        if line.startswith("SF:"):
            path = next(iter(project_path(line[3:].rstrip("\r\n"), root)), None)
        elif line.rstrip("\r\n") == "end_of_record":
            path = None
        elif line.startswith("DA:") and path in ranges:
            number, count = map(int, line[3:].split(",")[:2])
            if number <= 0 or count < 0:
                raise ValueError("Invalid LCOV line counts")
            if any(start <= number <= end for start, end in ranges[path]):
                hits[path][number] = hits[path].get(number, 0) + count
    return {
        path: {
            "instrumented": len(hits[path]),
            "covered": sum(count > 0 for count in hits[path].values()),
            "unmapped": sum(end - start + 1 for start, end in spans) - len(hits[path]),
        }
        for path, spans in sorted(ranges.items())
    }


def summary(text):
    print(text)
    if filename := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(filename, "a", encoding="utf-8") as report:
            report.write(text + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("docs-only", "plan", "quality"))
    parser.add_argument("--execute-services", action="store_true")
    parser.add_argument("--event", default="pull_request")
    parser.add_argument("--base", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--tested", required=True)
    args = parser.parse_args()
    root = ROOT.resolve()
    if args.mode == "docs-only":
        try:
            actual_base = _merge_actual_base(args.base, args.head, args.tested, root)
            paths = changed_paths(actual_base, args.tested, root)
            selected = docs_only(paths, actual_base, args.tested, root)
        except (ValueError, UnicodeError, subprocess.CalledProcessError):
            selected = False
        if selected:
            docs_scope = execution_scope("docs")
            summary("Markdown-only PR: no build, tests, Clippy, coverage or Sonar required.")
            write_outputs(docs_only=True, selection=docs_scope,
                          matrices={group: {"include": []} for group in INVENTORY["coverage"]})
        else:
            write_outputs(docs_only=False)
        return

    actual_base = args.base
    try:
        if args.event == "pull_request":
            actual_base = _merge_actual_base(args.base, args.head, args.tested, root)
            paths = changed_paths(actual_base, args.tested, root)
    except (ValueError, UnicodeError, subprocess.CalledProcessError):
        if args.mode != "plan":
            summary("PR quality not measured: could not verify the checkout and PR merge parents.")
            return
        paths = None
        actual_base = args.base
    if args.mode == "plan":
        from pipeline import metadata, validate_inventory

        data = metadata(root)
        validate_inventory(data, root)
        default_full = pr_full_scope if args.event == "pull_request" else lambda: execution_scope("full")
        try:
            selected = service_scope(paths, actual_base, args.tested, data, root) \
                if args.execute_services and args.event == "pull_request" else default_full()
        except (UnicodeError, subprocess.CalledProcessError):
            selected = default_full()
        matrices = matrices_for_scope(data, selected, root)
        summary("### Service CI execution scope\n\n"
                "```json\n" + json.dumps(selected, indent=2) + "\n```")
        write_outputs(selection=selected, matrices=matrices)
        return

    ranges = changed_rust_ranges(actual_base, args.tested, paths, root)
    same_tree = git(root, "rev-parse", f"{args.head}^{{tree}}") == git(
        root, "rev-parse", f"{args.tested}^{{tree}}"
    )
    selected = parse_execution_scope(os.environ["CI_EXECUTION_SCOPE"])
    with (root / "lcov.info").open(encoding="utf-8") as lcov:
        files = patch_coverage(lcov, ranges, root)
        lcov.seek(0)
        reported = {
            path for line in lcov if line.startswith("SF:")
            for path in project_path(line[3:].rstrip("\r\n"), root)
        }
    missing = sorted(path for path in ranges
                     if "/tests/" not in path and path not in reported)
    coverage_compatible = selected["full"] or not missing
    directory = root / "target/sonar"
    with (directory / "clippy.json").open(encoding="utf-8") as original:
        diagnostics = list(filter_clippy((line for line in original if line.strip()), ranges, root))
    with (directory / "clippy-pr.json").open("x", encoding="utf-8", newline="\n") as report:
        report.writelines(diagnostics)
    value = {
        "identity": evidence_identity(), "base_sha": args.base, "head_sha": args.head,
        "coverage_scope": selected["coverage"], "changed_source_without_file_records": missing,
        "clippy_warnings": len(diagnostics), "changed_rust_lines": files,
    }
    with (directory / "pr-quality.json").open("x", encoding="utf-8") as report:
        json.dump(value, report, indent=2)
    totals = {key: sum(row[key] for row in files.values())
              for key in ("covered", "instrumented", "unmapped")}
    summary("### PR quality (same-run evidence)\n\n"
            f"- Changed Rust lines observed in LCOV: {totals['covered']} covered / "
            f"{totals['instrumented']} instrumented.\n"
            f"- Changed Rust lines without LCOV records: {totals['unmapped']} "
            "(may be non-executable, excluded, or unmeasured).\n"
            f"- Clippy records on changed lines: {len(diagnostics)}.")
    if not same_tree:
        summary("Sonar PR import not evaluated: the tested merge tree differs from the PR head. "
                "The same-run evidence above describes the tested merge.")
    if not coverage_compatible:
        summary("Sonar PR import not evaluated: selected coverage has no file records for "
                f"{len(missing)} changed Rust source file(s). See the evidence artifact.")
    write_outputs(report_ready=True, head_compatible=same_tree,
                  coverage_compatible=coverage_compatible, has_clippy=bool(diagnostics))


if __name__ == "__main__":
    main()
