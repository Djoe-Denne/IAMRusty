"""Local CI-parity preflight gate for oodhive (Windows- and Linux-safe).

Runs progressive local verification before opening or updating a PR so
formatting, Sonar-parity static rules, CI-parity Clippy, unit/gate tests,
and diff-scoped line coverage fail locally in seconds instead of burning
remote GitHub Actions cycles.

Usage examples:
  python -B ops/ci/preflight.py                     # Default CI mode (Stage 1 + Stage 2)
  python -B ops/ci/preflight.py --mode fast         # Stage 1 static/format/Sonar guards only
  python -B ops/ci/preflight.py --coverage          # Add Stage 3 local llvm-cov >= 90% diff gate
  python -B ops/ci/preflight.py --fmt-staged        # Pre-commit staged rustfmt check (no 32 KiB limit)
  python -B ops/ci/preflight.py --it hive-service:organization_custody
"""

from __future__ import annotations

import argparse
import difflib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from typing import Iterable, Sequence

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))

import pipeline  # noqa: E402
import pr_scope  # noqa: E402


MANIFESTO_OFFLINE_GATES = (
    "apparatus_p1_t7_gate",
    "apparatus_p2_t7_gate",
    "apparatus_p3_t2_gate",
    "apparatus_p4_t1_absence",
)

HUNK_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")
WILDCARD_USE_RE = re.compile(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+::\*)\s*;")
FN_DECL_RE = re.compile(
    r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?"
    r"(?:unsafe\s+)?(?:extern\s+\"[^\"]*\"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b"
)
# Matches suspicious hardcoded literal credentials (Sonar secrets:S2068 parity).
CREDENTIAL_LITERAL_RE = re.compile(
    r"""(?i)\b(?:password|passwd|secret_key|api_secret|client_secret|bearer_token|access_token)\b"""
    r"""\s*(?:=|:)\s*"([^"\r\n]{6,})" """.strip()
)
MAX_RUST_FN_LINES = 100
DEFAULT_MIN_COVERAGE = 90.0
K6_PROTOCOL_TRIGGER_PREFIXES = (
    "ops/tests/k6/",
    "workers/ext-authz/",
    "crates/browser-session-proof/",
    "services/IAMRusty/",
)
TENANT_VAULT_PROOF_TRIGGER_PREFIXES = (
    "crates/tenant-vault/",
    "ops/ci/tenant_vault_proof.py",
    "ops/deploy/security/postgres-rls-roles.sql",
)


def should_run_k6_protocol_guards(changed: Sequence[str]) -> bool:
    """True when browser-session, DPoP, IAM auth, or k6 harness files changed."""
    return any(p.startswith(K6_PROTOCOL_TRIGGER_PREFIXES) for p in changed)


def should_run_tenant_vault_proof(changed: Sequence[str]) -> bool:
    """True when tenant-vault, RLS policy SQL, or tenant-RLS migrations changed."""
    return any(
        p.startswith(TENANT_VAULT_PROOF_TRIGGER_PREFIXES)
        or p.endswith("_tenant_rls_policies.rs")
        or p.endswith("_harden_project_owner_scope.rs")
        for p in changed
    )


def discover_k6_node_tests(root: Path) -> list[str]:
    """Return sorted workspace-relative paths of k6 offline Node protocol tests."""
    tests_dir = root / "ops/tests/k6/tests"
    if not tests_dir.is_dir():
        return []
    found = sorted(tests_dir.glob("*.test.mjs")) + sorted(tests_dir.glob("*.test.cjs"))
    return [p.relative_to(root).as_posix() for p in found]


def _git_bytes(root: Path, *args: str) -> bytes:
    return subprocess.run(
        ["git", "--literal-pathspecs", *args],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout


def _git_lines(root: Path, *args: str) -> list[str]:
    raw = _git_bytes(root, *args)
    return [p.decode("utf-8", errors="strict") for p in raw.split(b"\0") if p]


def resolve_base_ref(root: Path, requested: str | None = None) -> str:
    """Resolve an explicit base ref or default to origin/master (fallback HEAD~1/HEAD)."""
    candidates = [requested] if requested else ["origin/master", "master", "HEAD~1", "HEAD"]
    for ref in candidates:
        if not ref:
            continue
        res = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}"],
            cwd=root,
            capture_output=True,
        )
        if res.returncode == 0:
            return ref
    raise RuntimeError("Could not resolve a valid Git base reference")


def collect_changed_paths(root: Path, base_ref: str, *, include_working_tree: bool = True) -> list[str]:
    """Return sorted workspace-relative POSIX paths changed vs base_ref (and optionally working tree)."""
    paths: set[str] = set()
    try:
        base_sha = _git_bytes(root, "merge-base", base_ref, "HEAD").decode("ascii").strip()
    except subprocess.CalledProcessError:
        base_sha = _git_bytes(root, "rev-parse", base_ref).decode("ascii").strip()
    paths.update(_git_lines(root, "diff", "--no-renames", "--name-only", "-z", base_sha, "HEAD", "--"))
    if include_working_tree:
        paths.update(_git_lines(root, "diff", "--no-renames", "--name-only", "-z", "--cached", "--"))
        paths.update(_git_lines(root, "diff", "--no-renames", "--name-only", "-z", "--"))
        paths.update(_git_lines(root, "ls-files", "--others", "--exclude-standard", "-z"))
    return sorted(p.replace("\\", "/") for p in paths if p and not p.startswith("rustycog/"))


def changed_line_ranges(
    root: Path, base_ref: str, rel_paths: Iterable[str], *, include_working_tree: bool = True
) -> dict[str, list[tuple[int, int]]]:
    """Compute 1-based added/modified line spans per file against merge-base(base_ref, HEAD)."""
    try:
        base_sha = _git_bytes(root, "merge-base", base_ref, "HEAD").decode("ascii").strip()
    except subprocess.CalledProcessError:
        base_sha = _git_bytes(root, "rev-parse", base_ref).decode("ascii").strip()

    ranges: dict[str, list[tuple[int, int]]] = {}
    for rel in rel_paths:
        target = root / rel
        if not target.is_file():
            continue
        tracked = subprocess.run(
            ["git", "ls-files", "--error-unmatch", "--", rel],
            cwd=root,
            capture_output=True,
        ).returncode == 0
        if not tracked:
            line_count = len(target.read_text(encoding="utf-8", errors="replace").splitlines())
            if line_count > 0:
                ranges[rel] = [(1, line_count)]
            continue
        diff_args = [
            "diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--no-color", "--unified=0",
            base_sha,
        ]
        if not include_working_tree:
            diff_args.append("HEAD")
        diff_args.extend(["--", rel])
        diff_text = _git_bytes(root, *diff_args).decode("utf-8", errors="replace")
        spans: list[tuple[int, int]] = []
        for line in diff_text.splitlines():
            match = HUNK_RE.match(line)
            if match:
                start = int(match.group(1))
                count = int(match.group(2) or "1")
                if count > 0:
                    spans.append((start, start + count - 1))
        if spans:
            ranges[rel] = spans
    return ranges


def detect_rust_edition(root: Path, rel_path: str) -> str:
    """Resolve the Cargo edition for a Rust file by walking up to the nearest Cargo.toml."""
    workspace_edition = "2021"
    root_manifest = root / "Cargo.toml"
    if root_manifest.is_file():
        ws = tomllib.loads(root_manifest.read_text(encoding="utf-8"))
        ws_ed = ws.get("workspace", {}).get("package", {}).get("edition")
        if isinstance(ws_ed, str):
            workspace_edition = ws_ed

    current = (root / rel_path).resolve().parent
    resolved_root = root.resolve()
    while True:
        candidate = current / "Cargo.toml"
        if candidate.is_file():
            data = tomllib.loads(candidate.read_text(encoding="utf-8"))
            pkg_ed = data.get("package", {}).get("edition")
            if isinstance(pkg_ed, str):
                return pkg_ed
            if isinstance(pkg_ed, dict) and pkg_ed.get("workspace") is True:
                return workspace_edition
        if current == resolved_root or current.parent == current:
            break
        current = current.parent
    return workspace_edition


def check_rustfmt_bytes(
    rel_path: str, raw_bytes: bytes, edition: str, *, runner=subprocess.run
) -> str | None:
    """Verify exact rustfmt parity via stdin without invoking filesystem child-module traversal."""
    normalized = raw_bytes.replace(b"\r\n", b"\n")
    proc = runner(
        ["rustfmt", "--edition", edition, "--emit", "stdout"],
        input=normalized,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        err = proc.stderr.decode("utf-8", errors="replace").strip()
        return f"[rustfmt] {rel_path} (edition {edition}): rustfmt failed: {err}"
    formatted = proc.stdout.replace(b"\r\n", b"\n")
    if formatted != normalized:
        diff = "".join(
            difflib.unified_diff(
                normalized.decode("utf-8", errors="replace").splitlines(keepends=True),
                formatted.decode("utf-8", errors="replace").splitlines(keepends=True),
                fromfile=f"a/{rel_path}",
                tofile=f"b/{rel_path}",
                n=2,
            )
        )
        preview = "\n".join(diff.splitlines()[:20])
        return f"[rustfmt] {rel_path} (edition {edition}) needs formatting:\n{preview}"
    return None


def check_staged_rustfmt(root: Path, *, runner=subprocess.run) -> list[str]:
    """Check staged .rs blobs from the Git index (immune to Windows 32 KiB argument limits)."""
    staged = _git_lines(root, "diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z", "--")
    rust_files = [
        p.replace("\\", "/")
        for p in staged
        if p.endswith(".rs") and not p.replace("\\", "/").startswith("rustycog/")
    ]
    failures: list[str] = []
    for rel in rust_files:
        blob = _git_bytes(root, "show", f":{rel}")
        edition = detect_rust_edition(root, rel)
        issue = check_rustfmt_bytes(rel, blob, edition, runner=runner)
        if issue:
            failures.append(issue)
    return failures


def _line_in_spans(line_no: int, spans: Sequence[tuple[int, int]]) -> bool:
    return any(start <= line_no <= end for start, end in spans)


def _ranges_overlap(start: int, end: int, spans: Sequence[tuple[int, int]]) -> bool:
    return any(start <= s_end and end >= s_start for s_start, s_end in spans)


def _strip_rust_strings_and_comments(line: str, in_block_comment: bool) -> tuple[str, bool]:
    """Strip Rust comments and string literals from a single line for brace counting."""
    out: list[str] = []
    i = 0
    n = len(line)
    in_string = False
    while i < n:
        if in_block_comment:
            if line[i : i + 2] == "*/":
                in_block_comment = False
                i += 2
            else:
                i += 1
            continue
        if in_string:
            if line[i] == "\\" and i + 1 < n:
                i += 2
            elif line[i] == '"':
                in_string = False
                i += 1
            else:
                i += 1
            continue
        if line[i : i + 2] == "//":
            break
        if line[i : i + 2] == "/*":
            in_block_comment = True
            i += 2
            continue
        if line[i] == '"':
            in_string = True
            i += 1
            continue
        if line[i] == "'":
            # Skip char literals like '{' or '\n' while ignoring lifetime tokens like 'a.
            if i + 2 < n and line[i + 1] == "\\" and i + 3 < n and line[i + 3] == "'":
                i += 4
                continue
            if i + 2 < n and line[i + 2] == "'":
                i += 3
                continue
        out.append(line[i])
        i += 1
    return "".join(out), in_block_comment


def _find_rust_functions(lines: Sequence[str]) -> list[tuple[str, int, int]]:
    """Return (name, start_line, end_line) for Rust functions with brace bodies."""
    results: list[tuple[str, int, int]] = []
    cleaned: list[str] = []
    in_block = False
    for line in lines:
        c, in_block = _strip_rust_strings_and_comments(line, in_block)
        cleaned.append(c)

    total = len(cleaned)
    idx = 0
    while idx < total:
        match = FN_DECL_RE.match(cleaned[idx])
        if not match:
            idx += 1
            continue
        fn_name = match.group(1)
        start_line = idx + 1
        depth = 0
        opened = False
        scan = idx
        while scan < total:
            segment = cleaned[scan]
            for ch in segment:
                if ch == "{":
                    depth += 1
                    opened = True
                elif ch == "}":
                    depth -= 1
                    if opened and depth == 0:
                        results.append((fn_name, start_line, scan + 1))
                        break
                elif ch == ";" and not opened:
                    # Trait method declaration without body
                    scan = total
                    break
            if opened and depth == 0:
                break
            scan += 1
        idx += 1
    return results


def _cfg_test_start_line(lines: Sequence[str]) -> int | None:
    """Return the 1-based line where an inline #[cfg(test)] mod block begins, if any."""
    for idx, line in enumerate(lines, start=1):
        if re.match(r"^\s*#\[cfg\(test\)\]", line):
            return idx
    return None


def check_static_sonar_guards(
    rel_path: str, content: str, changed_spans: Sequence[tuple[int, int]], *, max_fn_lines: int = MAX_RUST_FN_LINES
) -> list[str]:
    """Run fast local Sonar-parity checks on changed Rust code."""
    violations: list[str] = []
    lines = content.splitlines()
    is_test_file = "/tests/" in f"/{rel_path}" or rel_path.startswith("tests/")
    cfg_test_line = _cfg_test_start_line(lines)

    for line_no, raw_line in enumerate(lines, start=1):
        if not _line_in_spans(line_no, changed_spans):
            continue
        in_test_section = is_test_file or (cfg_test_line is not None and line_no >= cfg_test_line)
        stripped = raw_line.strip()
        if stripped.startswith("//"):
            continue

        # 1. Wildcard imports (Sonar rust:S2208) in production code
        wc = WILDCARD_USE_RE.match(raw_line)
        if wc and not in_test_section:
            target = wc.group(1).strip()
            if not target.endswith("prelude::*"):
                violations.append(
                    f"[sonar:S2208] {rel_path}:{line_no}: avoid wildcard import `use {target};` in production code"
                )

        # 2. Suspicious hardcoded credential literals (Sonar secrets:S2068)
        cred = CREDENTIAL_LITERAL_RE.search(raw_line)
        if cred:
            literal = cred.group(1)
            if not re.fullmatch(r"[A-Z0-9_./:-]+", literal) and "example" not in literal.lower():
                violations.append(
                    f"[sonar:S2068] {rel_path}:{line_no}: hardcoded credential-like literal detected; "
                    "use test fixtures, env vars, or dynamic builders"
                )

    # 3. Changed Rust functions <= max_fn_lines (project invariant in AGENTS.md)
    for fn_name, start_line, end_line in _find_rust_functions(lines):
        length = end_line - start_line + 1
        if length > max_fn_lines and _ranges_overlap(start_line, end_line, changed_spans):
            violations.append(
                f"[rust-fn-length] {rel_path}:{start_line}-{end_line}: fn `{fn_name}` is {length} lines "
                f"(limit {max_fn_lines} lines after rustfmt)"
            )
    return violations


def load_ci_clippy_aliases(root: Path) -> tuple[list[str], list[str]]:
    """Read authoritative CI Clippy flags straight from .cargo/config.toml."""
    config = tomllib.loads((root / ".cargo/config.toml").read_text(encoding="utf-8"))
    prod = list(config["alias"]["clippy-ci-production"])
    tests = list(config["alias"]["clippy-ci-tests"])
    return prod, tests


def build_scoped_clippy_command(alias_args: Sequence[str], packages: Sequence[str]) -> list[str]:
    """Replace --workspace in a .cargo/config.toml Clippy alias with -p <pkg> arguments."""
    if not packages:
        return ["cargo", *alias_args]
    out = ["cargo"]
    replaced = False
    for arg in alias_args:
        if arg == "--workspace" and not replaced:
            for pkg in sorted(set(packages)):
                out.extend(["-p", pkg])
            replaced = True
        else:
            out.append(arg)
    return out


def parse_clippy_json_issues(
    stdout_text: str, root: Path, touched_paths: set[str]
) -> list[dict[str, object]]:
    """Extract compiler errors and clippy warnings anchored in touched_paths."""
    resolved_root = root.resolve()
    hits: dict[tuple[str, str, int, str, str], dict[str, object]] = {}
    for raw in stdout_text.splitlines():
        if not raw.startswith("{"):
            continue
        try:
            rec = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if rec.get("reason") != "compiler-message":
            continue
        msg = rec.get("message") or {}
        level = msg.get("level")
        code = (msg.get("code") or {}).get("code", "")
        if level != "error" and not (level == "warning" and code.startswith("clippy::")):
            continue
        spans = msg.get("spans") or []
        primary = next((s for s in spans if s.get("is_primary")), spans[0] if spans else None)
        if not primary:
            if level == "error":
                key = ("error", "<workspace>", 0, code, msg.get("message", ""))
                hits[key] = {
                    "level": level, "file": "<workspace>", "line": 0,
                    "code": code, "message": msg.get("message", ""),
                }
            continue
        candidates = pr_scope.project_path(primary.get("file_name"), resolved_root, rec.get("manifest_path"))
        rel = next((p for p in candidates if (resolved_root / p).is_file()), None)
        if rel is None and candidates:
            rel = candidates[0]
        if rel is None:
            rel = str(primary.get("file_name", "")).replace("\\", "/")
        if level == "error" or rel in touched_paths:
            line_no = int(primary.get("line_start", 0))
            key = (level, rel, line_no, code, msg.get("message", ""))
            hits[key] = {
                "level": level, "file": rel, "line": line_no,
                "code": code, "message": msg.get("message", ""),
            }
    return [hits[k] for k in sorted(hits)]


def affected_rust_packages(root: Path, changed_paths: Sequence[str], metadata: dict) -> list[str]:
    """Map changed Rust/Cargo paths to workspace package names without compiling the entire monorepo."""
    directories = {
        Path(pkg["manifest_path"]).resolve().parent: pkg["name"]
        for pkg in metadata["packages"]
    }
    packages: set[str] = set()
    for rel in changed_paths:
        if not (rel.endswith(".rs") or rel.endswith(".sql") or rel.endswith("Cargo.toml")):
            continue
        if rel == "Cargo.toml":
            continue
        full = (root / rel).resolve()
        pkg_dir = next((d for d in full.parents if d in directories), None)
        if pkg_dir is not None:
            packages.add(directories[pkg_dir])
    return sorted(packages)


def evaluate_lcov_diff_gate(
    lcov_text: str,
    ranges: dict[str, list[tuple[int, int]]],
    root: Path,
    min_percent: float = DEFAULT_MIN_COVERAGE,
) -> tuple[bool, float, int, int, dict[str, dict[str, int]]]:
    """Evaluate diff-line coverage using ops/ci/pr_scope.patch_coverage against min_percent."""
    prod_ranges = {p: s for p, s in ranges.items() if "/tests/" not in f"/{p}" and not p.startswith("tests/")}
    if not prod_ranges:
        return True, 100.0, 0, 0, {}
    files = pr_scope.patch_coverage(lcov_text.splitlines(), prod_ranges, root.resolve())
    covered = sum(row["covered"] for row in files.values())
    instrumented = sum(row["instrumented"] for row in files.values())
    if instrumented == 0:
        return True, 100.0, 0, 0, files
    pct = (covered / instrumented) * 100.0
    return pct >= min_percent, pct, covered, instrumented, files


def _run_step(label: str, cmd: Sequence[str], *, cwd: Path, env: dict[str, str] | None = None) -> str | None:
    print(f"[preflight] {label}: {' '.join(cmd)}")
    proc = subprocess.run(cmd, cwd=cwd, env=env, text=True, capture_output=True, encoding="utf-8", errors="replace")
    if proc.returncode != 0:
        tail = "\n".join((proc.stdout + "\n" + proc.stderr).strip().splitlines()[-40:])
        return f"[{label}] FAILED (exit {proc.returncode}):\n{tail}"
    return None


def _run_stage1_static(
    root: Path, changed: list[str], rust_ranges: dict[str, list[tuple[int, int]]]
) -> list[str]:
    failures: list[str] = []
    rust_files = [p for p in changed if p.endswith(".rs") and (root / p).is_file()]
    if rust_files:
        print(f"[preflight] Checking rustfmt + Sonar static guards on {len(rust_files)} changed Rust file(s)...")
        for rel in rust_files:
            raw = (root / rel).read_bytes()
            edition = detect_rust_edition(root, rel)
            fmt_err = check_rustfmt_bytes(rel, raw, edition)
            if fmt_err:
                failures.append(fmt_err)
            spans = rust_ranges.get(rel)
            if spans:
                text = raw.decode("utf-8", errors="replace")
                failures.extend(check_static_sonar_guards(rel, text, spans))

    if any(p.endswith(("Cargo.toml", "Cargo.lock")) or p in (".github/ci/inventory.json", "ops/ci/pipeline.py")
           for p in changed):
        err = _run_step("ci-inventory", [sys.executable, "-B", "ops/ci/pipeline.py", "inventory"], cwd=root)
        if err:
            failures.append(err)

    err = _run_step("budget-check", [sys.executable, "-B", "ops/ci/budget_check.py"], cwd=root)
    if err:
        failures.append(err)

    if any(p.startswith(("contracts/", "web/")) or "/http/" in p for p in changed):
        err = _run_step(
            "contract-proof",
            [
                sys.executable, "-B", "ops/ci/contract_proof.py", "verify",
                "--contract", "contracts/web-backend-contract.json", "--verify-mutations",
            ],
            cwd=root,
        )
        if err:
            failures.append(err)

    if should_run_tenant_vault_proof(changed):
        err = _run_step(
            "tenant-vault-proof",
            [sys.executable, "-B", "ops/ci/tenant_vault_proof.py", "--verify-mutations"],
            cwd=root,
        )
        if err:
            failures.append(err)

    if any(p.endswith((".rs", "Cargo.toml", "Cargo.lock", ".fga", ".yml", ".yaml"))
           or p == "deny.toml"
           or p.startswith(("ops/architecture-check/", "ops/deploy/security/", "ops/deploy/openbao/"))
           for p in changed):
        err = _run_step(
            "architecture-check",
            ["cargo", "run", "--quiet", "--locked", "--manifest-path", "ops/architecture-check/Cargo.toml"],
            cwd=root,
        )
        if err:
            failures.append(err)
    return failures


def _select_ops_test_files(root: Path, changed: Sequence[str], *, run_all: bool = False) -> list[str]:
    """Select targeted ops/tests unittest files for fast local parity (or all when requested)."""
    tests_dir = root / "ops/tests"
    if not tests_dir.is_dir():
        return []
    if run_all:
        return [str(p.relative_to(root).as_posix()) for p in sorted(tests_dir.glob("test_*.py"))]

    selected: set[str] = set()
    for rel in changed:
        if rel.startswith("ops/tests/test_") and rel.endswith(".py"):
            selected.add(rel)
        elif rel == "ops/ci/preflight.py" or rel == ".githooks/pre-commit":
            selected.update({"ops/tests/test_preflight.py", "ops/tests/test_staged_inventory.py"})
        elif rel == "ops/ci/budget_check.py":
            selected.add("ops/tests/test_ci_budget.py")
        elif rel == "ops/ci/contract_proof.py" or rel.startswith("contracts/"):
            selected.add("ops/tests/test_contract_proof.py")
        elif rel in ("ops/ci/pipeline.py", "ops/ci/staged_inventory.py", ".github/ci/inventory.json"):
            selected.update({"ops/tests/test_staged_inventory.py", "ops/tests/test_ci_budget.py"})
        elif rel in ("ops/ci/pr_scope.py", "ops/ci/reports.py"):
            selected.add("ops/tests/test_pr_scope.py")
        elif rel == "ops/ci/artifact_download.py":
            selected.add("ops/tests/test_artifact_download.py")
        elif rel == ".cargo/config.toml" or rel.startswith(".github/workflows/ci.yml"):
            selected.update({"ops/tests/test_clippy_profile.py", "ops/tests/test_infra_static.py"})
        elif rel.startswith("ops/deploy/production-images/"):
            selected.add("ops/tests/test_production_images.py")
        elif rel == "ops/tests/infra-static.sh":
            selected.add("ops/tests/test_infra_static.py")
        elif (
            rel == "ops/ci/tenant_vault_proof.py"
            or rel.startswith(("crates/tenant-vault/", "ops/deploy/"))
            or rel == ".github/workflows/supply-chain.yml"
        ):
            selected.add("ops/tests/test_fortress_policies.py")
    return sorted(p for p in selected if (root / p).is_file())


def _run_stage2_ci_parity(
    root: Path, changed: list[str], packages: list[str], *, all_ops_tests: bool = False
) -> list[str]:
    failures: list[str] = []
    touched_set = set(changed)

    if packages:
        prod_alias, tests_alias = load_ci_clippy_aliases(root)
        for lane_name, alias in (("clippy-production", prod_alias), ("clippy-tests", tests_alias)):
            cmd = build_scoped_clippy_command(alias, packages)
            print(f"[preflight] {lane_name} ({', '.join(packages)})...")
            proc = subprocess.run(cmd, cwd=root, capture_output=True, text=True, encoding="utf-8", errors="replace")
            issues = parse_clippy_json_issues(proc.stdout, root, touched_set)
            if proc.returncode != 0 and not issues:
                tail = "\n".join(proc.stderr.strip().splitlines()[-30:])
                failures.append(f"[{lane_name}] cargo clippy exited {proc.returncode}:\n{tail}")
            for issue in issues:
                failures.append(
                    f"[{lane_name}] {issue['file']}:{issue['line']} ({issue['code']}): {issue['message']}"
                )

        pkg_args = [arg for pkg in packages for arg in ("-p", pkg)]
        rust_test_env = {**os.environ, "RUN_ENV": os.environ.get("RUN_ENV", "test")}
        err = _run_step(
            "rust-unit-tests",
            ["cargo", "test", "--locked", *pkg_args, "--lib", "--bins"],
            cwd=root,
            env=rust_test_env,
        )
        if err:
            failures.append(err)

    if any(p.startswith("services/Manifesto/") for p in changed):
        gate_args = [arg for gate in MANIFESTO_OFFLINE_GATES for arg in ("--test", gate)]
        err = _run_step(
            "manifesto-apparatus-gates",
            ["cargo", "test", "--locked", "-p", "manifesto-service", *gate_args],
            cwd=root,
        )
        if err:
            failures.append(err)

    if any(p.startswith(("ops/", ".github/", ".githooks/", ".cargo/")) for p in changed):
        env = {**os.environ, "AIFORALL_IMAGE_REBUILD_PROOF": "0"}
        selected_tests = _select_ops_test_files(root, changed, run_all=all_ops_tests)
        if selected_tests:
            err = _run_step(
                "ops-python-tests",
                [sys.executable, "-B", "-m", "unittest", *selected_tests],
                cwd=root,
                env=env,
            )
            if err:
                failures.append(err)

    if should_run_k6_protocol_guards(changed):
        node_tests = discover_k6_node_tests(root)
        if node_tests and shutil.which("node"):
            err = _run_step("k6-node-tests", ["node", "--test", *node_tests], cwd=root)
            if err:
                failures.append(err)
        k6_bin = os.environ.get("AIFORALL_K6") or shutil.which("k6")
        goja_test = root / "ops/tests/k6/tests/test_goja_dpop_protocol.py"
        if k6_bin and goja_test.is_file():
            err = _run_step(
                "k6-goja-dpop-protocol",
                [sys.executable, "-B", "-m", "unittest", "ops/tests/k6/tests/test_goja_dpop_protocol.py"],
                cwd=root,
            )
            if err:
                failures.append(err)

    if any(p.startswith("ops/tests/k6/") for p in changed):
        err = _run_step(
            "k6-python-tests",
            [sys.executable, "-B", "-m", "unittest", "discover", "-s", "ops/tests/k6/tests", "-p", "test_*.py"],
            cwd=root,
        )
        if err:
            failures.append(err)
    return failures


def _run_stage3_coverage(
    root: Path,
    packages: list[str],
    rust_ranges: dict[str, list[tuple[int, int]]],
    it_targets: Sequence[str],
    min_coverage: float,
) -> list[str]:
    if not packages:
        print("[preflight] coverage: no changed Rust packages, skipping llvm-cov.")
        return []
    with tempfile.TemporaryDirectory(prefix="preflight-lcov-") as tmp_dir:
        lcov_path = Path(tmp_dir) / "lcov.info"
        pkg_args = [arg for pkg in packages for arg in ("-p", pkg)]
        rust_test_env = {**os.environ, "RUN_ENV": os.environ.get("RUN_ENV", "test")}
        err = _run_step(
            "llvm-cov-unit",
            ["cargo", "llvm-cov", "--locked", "--no-report", *pkg_args, "--lib", "--bins"],
            cwd=root,
            env=rust_test_env,
        )
        if err:
            return [err]
        for spec in it_targets:
            if ":" not in spec:
                return [f"[coverage] Invalid --it spec {spec!r}; expected '<package>:<test_target>'"]
            pkg, target = spec.split(":", 1)
            err = _run_step(
                f"llvm-cov-it:{spec}",
                ["cargo", "llvm-cov", "--locked", "--no-report", "-p", pkg, "--test", target],
                cwd=root,
            )
            if err:
                return [err]
        err = _run_step(
            "llvm-cov-report",
            ["cargo", "llvm-cov", "report", "--lcov", "--output-path", str(lcov_path)],
            cwd=root,
        )
        if err:
            return [err]
        ok, pct, covered, instrumented, files = evaluate_lcov_diff_gate(
            lcov_path.read_text(encoding="utf-8"), rust_ranges, root, min_coverage
        )
        print(
            f"[preflight] diff-line coverage: {covered}/{instrumented} "
            f"({pct:.1f}%, threshold {min_coverage:.1f}%)"
        )
        if not ok:
            low = [
                f"  - {p}: {m['covered']}/{m['instrumented']}"
                for p, m in sorted(files.items())
                if m["instrumented"] > 0 and (m["covered"] / m["instrumented"]) * 100.0 < min_coverage
            ]
            return [
                f"[coverage] Changed Rust line coverage {pct:.1f}% ({covered}/{instrumented}) "
                f"< {min_coverage:.1f}%:\n" + "\n".join(low)
            ]
    return []


def _run_stage4_runtime(
    root: Path, it_targets: Sequence[str], k6_scenarios: Sequence[str], k6_receipt: str | None
) -> list[str]:
    failures: list[str] = []
    for spec in it_targets:
        if ":" not in spec:
            failures.append(f"[it] Invalid --it spec {spec!r}; expected '<package>:<test_target>'")
            continue
        pkg, target = spec.split(":", 1)
        err = _run_step(
            f"rust-it:{spec}",
            ["cargo", "test", "--locked", "-p", pkg, "--test", target],
            cwd=root,
        )
        if err:
            failures.append(err)
    for scenario in k6_scenarios:
        if k6_receipt:
            env = {**os.environ, "AIFORALL_TARGET_RECEIPT": k6_receipt}
            err = _run_step(f"k6-run:{scenario}", ["k6", "run", scenario], cwd=root, env=env)
        else:
            err = _run_step(f"k6-inspect:{scenario}", ["k6", "inspect", scenario], cwd=root)
        if err:
            failures.append(err)
    return failures


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--base", default=None, help="Git base ref (default: origin/master)")
    parser.add_argument(
        "--mode", choices=("fast", "ci", "full"), default="ci",
        help="fast = Stage 1 static; ci = Stage 1+2; full = Stage 1+2+3 coverage",
    )
    parser.add_argument("--coverage", action="store_true", help="Enable Stage 3 llvm-cov diff gate")
    parser.add_argument("--min-coverage", type=float, default=DEFAULT_MIN_COVERAGE)
    parser.add_argument("--committed-only", action="store_true", help="Ignore uncommitted working-tree edits")
    parser.add_argument("--fmt-staged", action="store_true", help="Pre-commit helper: check staged .rs formatting")
    parser.add_argument(
        "--it", dest="it_targets", action="append", default=[],
        help="Opt-in integration test target (<package>:<test_target>); repeatable",
    )
    parser.add_argument(
        "--k6", dest="k6_scenarios", action="append", default=[],
        help="Opt-in k6 scenario path (inspect offline, or run when --k6-target-receipt is passed)",
    )
    parser.add_argument(
        "--all-ops-tests", action="store_true",
        help="Run the entire ops/tests/test_*.py suite instead of changed-file selection",
    )
    parser.add_argument("--k6-target-receipt", default=None)
    args = parser.parse_args(argv)
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(line_buffering=True)
    root = args.root.resolve()

    if args.fmt_staged:
        fmt_failures = check_staged_rustfmt(root)
        if fmt_failures:
            print(f"Staged Rust formatting check FAILED ({len(fmt_failures)} file(s)):")
            for item in fmt_failures:
                print(item)
            return 1
        print("Staged Rust formatting check passed.")
        return 0

    base_ref = resolve_base_ref(root, args.base)
    include_wt = not args.committed_only
    changed = collect_changed_paths(root, base_ref, include_working_tree=include_wt)
    print(f"[preflight] mode={args.mode} base={base_ref} changed_files={len(changed)}")
    if not changed:
        print("[preflight] No changed files detected. PASS.")
        return 0

    rust_files = [p for p in changed if p.endswith(".rs")]
    rust_ranges = changed_line_ranges(root, base_ref, rust_files, include_working_tree=include_wt)
    failures = _run_stage1_static(root, changed, rust_ranges)

    packages: list[str] = []
    if args.mode in ("ci", "full") or args.coverage:
        if any(p.endswith((".rs", ".sql", "Cargo.toml")) for p in changed):
            packages = affected_rust_packages(root, changed, pipeline.metadata(root))

    if args.mode in ("ci", "full"):
        failures.extend(_run_stage2_ci_parity(root, changed, packages, all_ops_tests=args.all_ops_tests))

    run_cov = args.coverage or args.mode == "full"
    if run_cov:
        failures.extend(_run_stage3_coverage(root, packages, rust_ranges, args.it_targets, args.min_coverage))
    elif args.it_targets or args.k6_scenarios:
        failures.extend(_run_stage4_runtime(root, args.it_targets, args.k6_scenarios, args.k6_target_receipt))

    if failures:
        print(f"\n[preflight] FAILED with {len(failures)} issue(s):")
        for item in failures:
            print(f"  - {item}")
        return 1
    print("\n[preflight] ALL CHECKS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
