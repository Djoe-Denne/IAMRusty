"""Create and admit fresh, structurally valid Web coverage evidence."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess

from pipeline import ROOT, evidence_identity


SCHEMA = "aiforall.ci-web-coverage/v2"
ADMISSION_SCHEMA = "aiforall.ci-web-coverage-admission/v2"
MAX_REPORT_BYTES = 64 * 1024 ** 2
MAX_RECEIPT_BYTES = 1024 ** 2
SUMMARY_FIELDS = ("FNF", "FNH", "LF", "LH", "BRF", "BRH")
ALLOWED_FIELDS = {*SUMMARY_FIELDS, "FN", "FNDA", "DA", "BRDA"}
DRIVE_PATH = re.compile(r"^[A-Za-z]:")


def git(root, *args):
    return subprocess.run(
        ["git", *args], cwd=root, check=True, capture_output=True, text=True,
    ).stdout.strip()


def source_identity(root):
    return git(root, "rev-parse", "HEAD"), git(root, "rev-parse", "HEAD^{tree}")


def require_clean_source(root):
    status = git(root, "status", "--porcelain=v1", "--untracked-files=all")
    if status:
        raise ValueError("Coverage source worktree is not clean")


def node_version():
    return subprocess.run(
        ["node", "--version"], check=True, capture_output=True, text=True,
    ).stdout.strip()


def contained_path(root, raw):
    root = Path(root).resolve()
    candidate = Path(raw)
    if not candidate.is_absolute():
        candidate = root / candidate
    candidate = Path(os.path.abspath(candidate))
    try:
        relative = candidate.relative_to(root)
    except ValueError:
        raise ValueError("Evidence path escapes the repository") from None
    if ".." in relative.parts:
        raise ValueError("Evidence path contains parent traversal")
    current = root
    for part in relative.parts:
        current = current / part
        if current.is_symlink():
            raise ValueError(f"Evidence path contains a symlink: {relative.as_posix()}")
    return candidate


def read_bytes(root, raw, maximum):
    path = contained_path(root, raw)
    if not path.is_file():
        raise ValueError(f"Missing regular file: {path}")
    size = path.stat().st_size
    if size == 0 or size > maximum:
        raise ValueError(f"Empty or oversized evidence file: {path}")
    return path.read_bytes()


def sha256(raw):
    return hashlib.sha256(raw).hexdigest()


def file_sha256(root, raw):
    return sha256(read_bytes(root, raw, MAX_RECEIPT_BYTES))


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"Duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(root, raw, maximum=MAX_RECEIPT_BYTES):
    raw_bytes = read_bytes(root, raw, maximum)
    value = json.loads(raw_bytes.decode("utf-8", errors="strict"), object_pairs_hook=unique_object)
    if not isinstance(value, dict):
        raise ValueError("Evidence JSON must be an object")
    return value, raw_bytes


def canonical_source_path(raw):
    if (not raw or "\\" in raw or raw.startswith("/") or DRIVE_PATH.match(raw)
            or any(part in ("", ".", "..") for part in raw.split("/"))):
        raise ValueError(f"Non-canonical LCOV source path: {raw!r}")
    path = PurePosixPath(raw)
    if path.is_absolute() or path.as_posix() != raw:
        raise ValueError(f"Non-canonical LCOV source path: {raw!r}")
    return raw


def application_sources(root):
    root = Path(root).resolve()
    source_root = contained_path(root, "web/src")
    if not source_root.is_dir():
        raise ValueError("Missing Web application source directory")
    expected = []
    for path in source_root.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"Web application source contains a symlink: {path}")
        if (not path.is_file() or path.suffix not in (".ts", ".tsx")
                or path.name.endswith((".d.ts", ".test.ts", ".test.tsx"))):
            continue
        expected.append(path.relative_to(root).as_posix())
    if not expected:
        raise ValueError("No Web application sources found")
    return sorted(expected)


def nonnegative(value, label, *, positive=False):
    try:
        number = int(value)
    except (TypeError, ValueError):
        raise ValueError(f"Invalid {label} value") from None
    if number < 0 or positive and number == 0:
        raise ValueError(f"Invalid {label} value")
    return number


def validate_record(path, body):
    canonical_source_path(path)
    summaries = {field: [] for field in SUMMARY_FIELDS}
    lines, functions, function_hits, branches = {}, {}, {}, {}
    for line in body:
        field, separator, value = line.partition(":")
        if not separator or field not in ALLOWED_FIELDS:
            raise ValueError(f"Malformed LCOV record line: {line!r}")
        if field in summaries:
            summaries[field].append(value)
        elif field == "DA":
            parts = value.split(",")
            if len(parts) not in (2, 3):
                raise ValueError("Malformed LCOV DA record")
            number = nonnegative(parts[0], "DA line", positive=True)
            count = nonnegative(parts[1], "DA count")
            if number in lines:
                raise ValueError("Duplicate LCOV DA line")
            lines[number] = count
        elif field == "FN":
            number, separator, name = value.partition(",")
            if not separator or not name:
                raise ValueError("Malformed LCOV FN record")
            nonnegative(number, "FN line", positive=True)
            if name in functions:
                raise ValueError("Duplicate LCOV FN name")
            functions[name] = number
        elif field == "FNDA":
            count, separator, name = value.partition(",")
            if not separator or not name:
                raise ValueError("Malformed LCOV FNDA record")
            if name in function_hits:
                raise ValueError("Duplicate LCOV FNDA name")
            function_hits[name] = nonnegative(count, "FNDA count")
        elif field == "BRDA":
            parts = value.split(",")
            if len(parts) != 4:
                raise ValueError("Malformed LCOV BRDA record")
            number = nonnegative(parts[0], "BRDA line", positive=True)
            block = nonnegative(parts[1], "BRDA block")
            branch = nonnegative(parts[2], "BRDA branch")
            taken = 0 if parts[3] == "-" else nonnegative(parts[3], "BRDA taken")
            key = (number, block, branch)
            if key in branches:
                raise ValueError("Duplicate LCOV BRDA branch")
            branches[key] = taken
    values = {}
    for field, entries in summaries.items():
        if len(entries) != 1:
            raise ValueError(f"LCOV record requires exactly one {field} summary")
        values[field] = nonnegative(entries[0], field)
    if values["LF"] != len(lines) or values["LH"] != sum(count > 0 for count in lines.values()):
        raise ValueError("LCOV line summaries contradict DA records")
    if (values["FNF"] != len(functions) or set(functions) != set(function_hits)
            or values["FNH"] != sum(count > 0 for count in function_hits.values())):
        raise ValueError("LCOV function summaries contradict FN/FNDA records")
    if values["BRF"] != len(branches) or values["BRH"] != sum(count > 0 for count in branches.values()):
        raise ValueError("LCOV branch summaries contradict BRDA records")


def parse_report(root, raw):
    report = read_bytes(root, raw, MAX_REPORT_BYTES)
    text = report.decode("utf-8", errors="strict")
    if "\x00" in text:
        raise ValueError("LCOV contains NUL bytes")
    records = []
    current = None
    for line in text.splitlines():
        if line.startswith("TN:"):
            if current is not None:
                raise ValueError("LCOV record starts before the previous record ends")
            current = {"path": None, "body": []}
        elif current is None:
            raise ValueError("LCOV content outside a record")
        elif line.startswith("SF:"):
            if current["path"] is not None:
                raise ValueError("Duplicate SF line in one LCOV record")
            current["path"] = canonical_source_path(line[3:])
        elif line == "end_of_record":
            if current["path"] is None:
                raise ValueError("LCOV record has no SF line")
            validate_record(current["path"], current["body"])
            records.append(current["path"])
            current = None
        else:
            current["body"].append(line)
    if current is not None or not records:
        raise ValueError("Empty or unterminated LCOV report")
    if len(records) != len(set(records)):
        raise ValueError("Duplicate LCOV source records")
    expected = application_sources(root)
    if set(records) != set(expected):
        missing = sorted(set(expected) - set(records))
        unexpected = sorted(set(records) - set(expected))
        raise ValueError(f"LCOV source inventory mismatch: missing={missing}, unexpected={unexpected}")
    return report, records


def tool_identity(root, node):
    package, _ = read_json(root, "web/package.json")
    dev_deps = package.get("devDependencies", {})
    if not isinstance(dev_deps, dict):
        raise ValueError("Web package devDependencies must be an object")
    vitest_version = dev_deps.get("vitest")
    if not isinstance(vitest_version, str) or not vitest_version:
        raise ValueError("Web package has no explicit Vitest version")
    playwright_version = dev_deps.get("@playwright/test")
    if not isinstance(playwright_version, str) or not playwright_version:
        raise ValueError("Web package has no explicit Playwright version")
    return {
        "tool": {
            "node": node,
            "playwright": playwright_version,
            "vitest": vitest_version,
        },
        "merge_script_sha256": file_sha256(root, "web/tooling/merge-coverage.mjs"),
        "coverage_runner_sha256": file_sha256(root, "web/tooling/run-merged-coverage.mjs"),
        "playwright_shards_sha256": file_sha256(root, "web/tooling/playwright-shards.ts"),
        "playwright_fixture_sha256": file_sha256(root, "web/e2e-login/coverageFixture.ts"),
        "package_json_sha256": file_sha256(root, "web/package.json"),
        "package_lock_sha256": file_sha256(root, "web/package-lock.json"),
        "playwright_login_config_sha256": file_sha256(root, "web/playwright.login.config.ts"),
        "vitest_config_sha256": file_sha256(root, "web/vitest.config.ts"),
    }


def expected_receipt(root, report, identity, source_sha, source_tree, node):
    if source_sha != identity["GITHUB_SHA"]:
        raise ValueError("Coverage source commit differs from the tested commit")
    raw, files = parse_report(root, report)
    receipt = {
        "schema": SCHEMA,
        "identity": {
            "GITHUB_SHA": source_sha,
            "GITHUB_RUN_ID": identity["GITHUB_RUN_ID"],
            "GITHUB_RUN_ATTEMPT": identity["GITHUB_RUN_ATTEMPT"],
            "source_tree": source_tree,
        },
        "test_status": 0,
        "report": "lcov.info",
        "report_sha256": sha256(raw),
        "source_files": files,
        **tool_identity(root, node),
    }
    return raw, receipt


def identity_for_attempt(identity, producer_attempt):
    if producer_attempt is None:
        return identity
    if (not re.fullmatch(r"[1-9][0-9]*", producer_attempt)
            or int(producer_attempt) > int(identity["GITHUB_RUN_ATTEMPT"])):
        raise ValueError("Invalid producer attempt for this CI run")
    return {**identity, "GITHUB_RUN_ATTEMPT": producer_attempt}


def prepare_output(root, raw):
    output = contained_path(root, raw)
    if output.exists():
        raise ValueError(f"Refusing stale evidence output: {output}")
    output.mkdir(parents=True)
    return output


def write_new(path, raw):
    with path.open("xb") as stream:
        stream.write(raw)


def create(root, report, output, *, identity=None, source=None, node=None):
    root = Path(root).resolve()
    require_clean_source(root)
    identity = identity or evidence_identity()
    source_sha, source_tree = source or source_identity(root)
    raw, receipt = expected_receipt(
        root, report, identity, source_sha, source_tree, node or node_version())
    destination = prepare_output(root, output)
    write_new(destination / "lcov.info", raw)
    write_new(destination / "receipt.json",
              (json.dumps(receipt, indent=2, sort_keys=True) + "\n").encode("utf-8"))
    return receipt


def admit(root, source, output, *, identity=None, producer_attempt=None, source_tree=None, node=None):
    root = Path(root).resolve()
    require_clean_source(root)
    identity = identity or evidence_identity()
    producer_identity = identity_for_attempt(identity, producer_attempt)
    source_tree = source_tree or source_identity(root)[1]
    raw, expected = expected_receipt(
        root, Path(source) / "lcov.info", producer_identity, producer_identity["GITHUB_SHA"],
        source_tree, node or node_version())
    receipt, receipt_raw = read_json(root, Path(source) / "receipt.json")
    if type(receipt.get("test_status")) is not int or receipt["test_status"] != 0:
        raise ValueError("Web coverage test_status must be the integer zero")
    if receipt != expected:
        raise ValueError("Web coverage receipt is stale, foreign or inconsistent")
    destination = prepare_output(root, output)
    write_new(destination / "lcov.info", raw)
    write_new(destination / "receipt.json", receipt_raw)
    admission = {
        "schema": ADMISSION_SCHEMA,
        "producer_identity": expected["identity"],
        "admission_identity": {**identity, "source_tree": source_tree},
        "report_sha256": expected["report_sha256"],
        "receipt_sha256": sha256(receipt_raw),
        "validated": True,
    }
    write_new(destination / "admission.json",
              (json.dumps(admission, indent=2, sort_keys=True) + "\n").encode("utf-8"))
    return admission


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    create_parser = commands.add_parser("create")
    create_parser.add_argument("--root", type=Path, default=ROOT)
    create_parser.add_argument("--report", type=Path, required=True)
    create_parser.add_argument("--output", type=Path, required=True)
    admit_parser = commands.add_parser("admit")
    admit_parser.add_argument("--root", type=Path, default=ROOT)
    admit_parser.add_argument("--source", type=Path, required=True)
    admit_parser.add_argument("--output", type=Path, required=True)
    admit_parser.add_argument("--producer-attempt", required=True)
    args = parser.parse_args(argv)
    if args.command == "create":
        receipt = create(args.root, args.report, args.output)
        print(json.dumps({"schema": SCHEMA, "report_sha256": receipt["report_sha256"]}, sort_keys=True))
    else:
        admission = admit(args.root, args.source, args.output,
                          producer_attempt=args.producer_attempt)
        print(json.dumps({"schema": ADMISSION_SCHEMA,
                          "report_sha256": admission["report_sha256"]}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
