"""Compare complete Clippy runs on the PR merge and its exact base."""

import argparse
from collections import defaultdict
import json
from pathlib import Path

from pipeline import ROOT
from pr_scope import git, pr_paths, project_path, summary
from reports import complete_clippy_report


def tracked_rust(root):
    return {path for path in git(root, "ls-files", "-z").decode("utf-8").split("\0")
            if path.endswith(".rs")}


def renamed_paths(root, base, tested):
    records = iter(git(root, "diff", "--name-status", "-z", "--find-renames", base, tested)
                   .decode("utf-8").rstrip("\0").split("\0"))
    renames = {}
    for status in records:
        if not status:
            break
        path = next(records)
        if status.startswith(("R", "C")):
            target = next(records)
            if status.startswith("R"):
                renames[path] = target
    return renames


def warnings(report, root, tracked, renames=None):
    """Keep warnings in tracked Rust, with one occurrence per primary location."""
    renames = renames or {}
    by_content = defaultdict(set)
    for line in report.splitlines():
        if not line.strip():
            continue
        record = json.loads(line)
        if record.get("reason") != "compiler-message":
            continue
        message = record["message"]
        rule = (message.get("code") or {}).get("code", "")
        if message.get("level") != "warning" or not rule.startswith("clippy::"):
            continue
        for span in message.get("spans", ()):
            if not span.get("is_primary"):
                continue
            paths = project_path(span.get("file_name"), root, record.get("manifest_path"))
            path = next((p for p in paths if (root / p).is_file()), None)
            if path not in tracked:
                continue
            # Compare source text, not absolute paths or line offsets. Count
            # separate locations even when two snippets have identical text.
            source = tuple(part["text"].strip() for part in span["text"])
            key = (renames.get(path, path), rule, message["message"], source)
            location = (span["line_start"], span["column_start"],
                        span["line_end"], span["column_end"])
            by_content[key].add(location)
    return by_content


def introduced_warnings(base, tested):
    for (path, rule, message, source), locations in sorted(tested.items()):
        previous = base.get((path, rule, message, source), set())
        # Exact sites take priority when some identical occurrences shifted.
        unmatched = sorted(locations - previous)
        moved = len(previous - locations)
        for line, column, _, _ in unmatched[moved:]:
            yield {"file": path, "line": line, "column": column,
                   "rule": rule, "message": message}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, help="PR base SHA")
    parser.add_argument("--head", required=True, help="PR head SHA")
    parser.add_argument("--tested", required=True, help="Tested PR merge SHA")
    parser.add_argument("--base-checkout", type=Path, required=True)
    parser.add_argument("--tested-report", type=Path, required=True)
    args = parser.parse_args()
    root = ROOT.resolve()
    base = args.base_checkout.resolve()
    pr_paths(args.base, args.head, args.tested, root)
    if git(base, "rev-parse", "HEAD").decode("ascii").strip() != args.base:
        raise ValueError("Clippy baseline checkout is not the exact PR base")
    baseline = warnings(complete_clippy_report(base / "target/sonar"), base, tracked_rust(base),
                        renamed_paths(root, args.base, args.tested))
    tested = warnings(complete_clippy_report(args.tested_report), root, tracked_rust(root))
    regressions = list(introduced_warnings(baseline, tested))
    if regressions:
        summary(f"Clippy introduced {len(regressions)} warning(s) relative to the exact PR base.")
        for warning in regressions:
            print("Clippy regression: " + json.dumps(warning, ensure_ascii=True))
        return 1
    summary("No Clippy regressions relative to the exact PR base.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
