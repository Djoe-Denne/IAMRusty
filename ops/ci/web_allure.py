"""Sanitized Playwright Web E2E projection and Allure report merger.

Projects only allowlisted fields (spec filename, test title, canonical STORY-*
tags, shard number, status) from a Playwright JSON report into Allure 2 result files and
merges them cleanly into the staged k6 E2E Pages directory. Raw Playwright
stdout, stderr, error stacks, URLs, cookies, and attachments are never retained.
"""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import html
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import sys
import uuid


SCHEMA = "aiforall.web-e2e-status/v1"
BACKLOG_TASKS_REL = Path("obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks")
MAX_REPORT_BYTES = 32 * 1024 * 1024
MAX_TASK_FILE_BYTES = 256 * 1024
MAX_RESULT_FILE_BYTES = 256 * 1024
MAX_WEB_RESULTS = 2000
MAX_TITLE_CHARS = 256
MAX_SUITE_DEPTH = 32

REPOSITORY_RE = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
SHA_RE = re.compile(r"[a-f0-9]{40}")
POSITIVE_INT_RE = re.compile(r"[1-9][0-9]*")
STORY_TAG_RE = re.compile(r"@?(STORY-[0-9]+(?:\.[0-9]+)*)")
FRONTMATTER_ID_RE = re.compile(r"^id:\s*(STORY-[0-9]+(?:\.[0-9]+)*)\s*$", re.MULTILINE)
FRONTMATTER_TITLE_RE = re.compile(r"^title:\s*(.+?)\s*$", re.MULTILINE)
SPEC_FILE_RE = re.compile(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.spec\.ts")
RESULT_FILENAME_RE = re.compile(r"[0-9a-f-]{36}-result\.json")

SPEC_FEATURES = {
    "account-protection.spec.ts": "Account protection",
    "browser-binding.spec.ts": "Browser session binding",
    "contract-twin-e2e.spec.ts": "Contract twin journeys",
    "custody.spec.ts": "Organization creation and key custody",
    "directory-access.spec.ts": "Managed directory access",
    "directory.spec.ts": "Directory synchronization and recovery",
    "email-signup.spec.ts": "Email signup",
    "email-verification.spec.ts": "Email verification",
    "organization-keys.spec.ts": "KMS rotation and withdrawal",
    "password-authority.spec.ts": "Password verification and availability",
    "password-recovery.spec.ts": "Password recovery",
    "pending-email-sign-in.spec.ts": "Pending email sign-in",
    "public-project.spec.ts": "Public project access",
    "sign-in.spec.ts": "Sign-in surface",
    "work-admin.spec.ts": "Organization work connections",
}

STATUS_MAP = {
    "expected": "passed",
    "passed": "passed",
    "flaky": "passed",
    "skipped": "skipped",
    "unexpected": "failed",
    "failed": "failed",
    "timedOut": "broken",
    "interrupted": "broken",
}


class WebAllureError(ValueError):
    """Fail-closed validation error for Web E2E Allure projection or merge."""


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise WebAllureError(message)


def _check_no_symlinks(path: Path) -> None:
    if path.is_symlink() or any(parent.is_symlink() for parent in path.parents):
        raise WebAllureError(f"Symlink rejected: {path}")


def _strict_json_bytes(raw: bytes, limit: int, label: str) -> object:
    _require(0 < len(raw) <= limit, f"Empty or oversized JSON ({label})")

    def unique_pairs(items: list[tuple[str, object]]) -> dict[str, object]:
        result: dict[str, object] = {}
        for key, value in items:
            if key in result:
                raise WebAllureError(f"Duplicate JSON key in {label}: {key}")
            result[key] = value
        return result

    def reject_constant(_token: str) -> None:
        raise WebAllureError(f"Non-finite JSON constant in {label}")

    try:
        return json.loads(
            raw.decode("utf-8", errors="strict"),
            object_pairs_hook=unique_pairs,
            parse_constant=reject_constant,
        )
    except WebAllureError:
        raise
    except (ValueError, UnicodeError, RecursionError):
        raise WebAllureError(f"Invalid JSON in {label}") from None


def _read_strict_json_dict(path: Path, limit: int, label: str) -> dict[str, object]:
    _check_no_symlinks(path)
    _require(path.is_file(), f"Missing regular file ({label}): {path}")
    size = path.stat().st_size
    _require(0 < size <= limit, f"Empty or oversized file ({label}): {path}")
    parsed = _strict_json_bytes(path.read_bytes(), limit, label)
    _require(isinstance(parsed, dict), f"JSON root must be an object ({label})")
    assert isinstance(parsed, dict)
    return parsed


def _write_json(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, sort_keys=True, ensure_ascii=False), encoding="utf-8")


def _clean_text(raw: object, max_len: int) -> str:
    _require(isinstance(raw, str), "Expected string field")
    assert isinstance(raw, str)
    cleaned = re.sub(r"[\x00-\x1f\x7f]+", " ", raw).strip()
    _require(bool(cleaned), "Text field must not be empty")
    return cleaned[:max_len]


def _story_epic(story_id: str) -> str:
    root_num = int(story_id.split("-", 1)[1].split(".", 1)[0])
    if 1 <= root_num <= 19:
        return "Account & Authentication"
    if 20 <= root_num <= 21:
        return "Platform & Transport"
    if root_num == 22:
        return "Cryptography & Security"
    if 23 <= root_num <= 31:
        return "Enterprise Identity & Directory"
    if 32 <= root_num <= 35:
        return "Organization Encryption & KMS"
    return "Product Capabilities"


def _strip_yaml_quotes(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
        return value[1:-1].strip()
    return value.strip()


def load_story_catalog(root: Path) -> dict[str, str]:
    """Load canonical STORY-XXX -> title map from tracked backlog task files."""
    tasks_dir = Path(root) / BACKLOG_TASKS_REL
    _check_no_symlinks(tasks_dir)
    _require(tasks_dir.is_dir(), f"Missing product backlog tasks directory: {tasks_dir}")
    catalog: dict[str, str] = {}
    for entry in sorted(tasks_dir.glob("story-*.md")):
        _check_no_symlinks(entry)
        if not entry.is_file():
            continue
        size = entry.stat().st_size
        _require(0 < size <= MAX_TASK_FILE_BYTES, f"Invalid backlog task file size: {entry.name}")
        text = entry.read_text(encoding="utf-8", errors="strict")
        if not text.startswith("---"):
            continue
        parts = text.split("---", 2)
        if len(parts) < 3:
            continue
        frontmatter = parts[1]
        id_match = FRONTMATTER_ID_RE.search(frontmatter)
        title_match = FRONTMATTER_TITLE_RE.search(frontmatter)
        if id_match and title_match:
            story_id = id_match.group(1)
            title = _clean_text(_strip_yaml_quotes(title_match.group(1)), 160)
            catalog[story_id] = title
    _require(bool(catalog), "No canonical STORY-* entries loaded from backlog")
    return catalog


def format_story_label(story_id: str, catalog: dict[str, str]) -> str:
    title = catalog.get(story_id)
    return f"{story_id} — {title}" if title else story_id


def _normalize_spec_file(raw: object) -> str:
    _require(isinstance(raw, str), "Playwright spec file must be a string")
    assert isinstance(raw, str)
    normalized = raw.replace("\\", "/").lstrip("./")
    if normalized.startswith("e2e-login/"):
        normalized = normalized[len("e2e-login/"):]
    _require(
        SPEC_FILE_RE.fullmatch(normalized) is not None and ".." not in PurePosixPath(normalized).parts,
        f"Invalid Playwright spec filename: {raw!r}",
    )
    return normalized


def _extract_story_tags(raw_tags: object) -> list[str]:
    if not isinstance(raw_tags, list):
        return []
    found: list[str] = []
    seen: set[str] = set()
    for item in raw_tags:
        if not isinstance(item, str):
            continue
        match = STORY_TAG_RE.fullmatch(item.strip())
        if match:
            story_id = match.group(1)
            if story_id not in seen:
                seen.add(story_id)
                found.append(story_id)
    return found


def _resolve_test_status(test_entry: dict[str, object]) -> str:
    top_status = test_entry.get("status")
    if isinstance(top_status, str) and top_status in STATUS_MAP:
        mapped = STATUS_MAP[top_status]
        if mapped != "failed":
            return mapped
    results = test_entry.get("results")
    if isinstance(results, list) and results:
        last = results[-1]
        if isinstance(last, dict):
            last_status = last.get("status")
            if isinstance(last_status, str) and last_status in STATUS_MAP:
                return STATUS_MAP[last_status]
    if isinstance(top_status, str) and top_status in STATUS_MAP:
        return STATUS_MAP[top_status]
    return "broken"


def _shard_number(test_entry: dict[str, object]) -> int | None:
    results = test_entry.get("results")
    if not isinstance(results, list) or not results or not isinstance(results[-1], dict):
        return None
    number = results[-1].get("shardIndex")
    if number is not None and (type(number) is not int or not 1 <= number <= 256):
        raise WebAllureError("Invalid Playwright shard number")
    return number


def _collect_spec_tests(
    spec: object,
    suite_file: str | None,
    parent_titles: tuple[str, ...],
    collected: list[dict[str, object]],
) -> None:
    if not isinstance(spec, dict):
        return
    spec_file = _normalize_spec_file(spec.get("file") or suite_file)
    spec_title = _clean_text(spec.get("title"), MAX_TITLE_CHARS)
    spec_tags = _extract_story_tags(spec.get("tags"))
    tests = spec.get("tests")
    _require(isinstance(tests, list) and bool(tests), f"Missing tests array for spec: {spec_title}")
    assert isinstance(tests, list)
    for test_entry in tests:
        _require(isinstance(test_entry, dict), f"Invalid test entry for spec: {spec_title}")
        assert isinstance(test_entry, dict)
        test_tags = _extract_story_tags(test_entry.get("tags"))
        merged_tags = list(dict.fromkeys([*spec_tags, *test_tags]))
        title = " > ".join((*parent_titles, spec_title)) if parent_titles else spec_title
        collected.append({
            "spec": spec_file,
            "title": title[:MAX_TITLE_CHARS],
            "stories": merged_tags,
            "status": _resolve_test_status(test_entry),
            "shard": _shard_number(test_entry),
        })
        _require(len(collected) <= MAX_WEB_RESULTS, "Playwright test count exceeds limit")


def _walk_suites(
    suites: object,
    parent_titles: tuple[str, ...],
    inherited_file: str | None,
    depth: int,
    collected: list[dict[str, object]],
) -> None:
    _require(depth <= MAX_SUITE_DEPTH, "Playwright suite nesting exceeds limit")
    if not isinstance(suites, list):
        return
    for suite in suites:
        if not isinstance(suite, dict):
            continue
        raw_file = suite.get("file")
        suite_file = raw_file if isinstance(raw_file, str) and raw_file else inherited_file
        suite_title = suite.get("title")
        next_titles = parent_titles
        if isinstance(suite_title, str) and suite_title.strip() and suite_title != raw_file:
            next_titles = (*parent_titles, _clean_text(suite_title, 128))
        specs = suite.get("specs")
        if isinstance(specs, list):
            for spec in specs:
                _collect_spec_tests(spec, suite_file, next_titles, collected)
        _walk_suites(suite.get("suites"), next_titles, suite_file, depth + 1, collected)


def _validate_stories(cases: list[dict[str, object]], catalog: dict[str, str], require_stories: bool) -> None:
    missing: list[str] = []
    unknown: list[str] = []
    for case in cases:
        stories = case["stories"]
        assert isinstance(stories, list)
        if require_stories and not stories:
            missing.append(f"{case['spec']} :: {case['title']}")
        for story_id in stories:
            if story_id not in catalog:
                unknown.append(f"{story_id} ({case['spec']} :: {case['title']})")
    if missing:
        sample = "; ".join(missing[:5])
        raise WebAllureError(f"{len(missing)} Web E2E test(s) missing @STORY-* tag: {sample}")
    if unknown:
        sample = "; ".join(unknown[:5])
        raise WebAllureError(f"Unknown @STORY-* tag(s) not in product backlog: {sample}")


def _build_allure_record(
    case: dict[str, object],
    occurrence: int,
    catalog: dict[str, str],
    job_run: str,
    attempt: str,
    run_url: str,
) -> dict[str, object]:
    spec = str(case["spec"])
    title = str(case["title"])
    status = str(case["status"])
    stories = list(case["stories"])  # type: ignore[arg-type]
    suffix = "" if occurrence == 1 else f" [{occurrence}]"
    full_name = f"Web E2E.{spec}.{title}{suffix}"
    identity = str(uuid.uuid5(uuid.NAMESPACE_URL, f"web-e2e:{job_run}:{attempt}:{full_name}"))
    stable_id = hashlib.sha256(f"web-e2e:{full_name}".encode("utf-8")).hexdigest()
    feature = SPEC_FEATURES.get(spec, spec.removesuffix(".spec.ts").replace("-", " ").capitalize())
    epics = list(dict.fromkeys(_story_epic(story_id) for story_id in stories)) or ["Web Experience"]
    labels: list[dict[str, str]] = [
        {"name": "parentSuite", "value": "Web E2E"},
        {"name": "suite", "value": spec},
        {"name": "feature", "value": feature},
        {"name": "tag", "value": "web-e2e"},
    ]
    if case["shard"] is not None:
        labels.append({"name": "tag", "value": f"web-shard-{case['shard']}"})
    for epic in epics:
        labels.append({"name": "epic", "value": epic})
    for story_id in stories:
        labels.append({"name": "story", "value": format_story_label(story_id, catalog)})
        labels.append({"name": "tag", "value": story_id})
    record: dict[str, object] = {
        "uuid": identity,
        "historyId": stable_id,
        "testCaseId": stable_id,
        "fullName": full_name,
        "name": f"{title}{suffix}",
        "status": status,
        "stage": "finished",
        "labels": labels,
    }
    if status != "passed":
        record["statusDetails"] = {
            "message": f"Web E2E test did not pass (status={status}); inspect private GitHub Actions run logs",
        }
        record["links"] = [{"name": "GitHub Actions run", "type": "link", "url": run_url}]
    return record


def project(
    root: Path,
    report_path: Path,
    output_dir: Path,
    repository: str,
    job_run: str,
    attempt: str,
    sha: str,
    *,
    require_stories: bool = True,
) -> dict[str, object]:
    """Project a Playwright JSON report into sanitized Allure 2 result files."""
    _require(REPOSITORY_RE.fullmatch(repository) is not None, "Invalid repository identifier")
    _require(SHA_RE.fullmatch(sha) is not None, "Invalid source SHA")
    _require(POSITIVE_INT_RE.fullmatch(job_run) is not None, "Invalid job run id")
    _require(POSITIVE_INT_RE.fullmatch(attempt) is not None, "Invalid run attempt")

    output_dir = Path(output_dir)
    _check_no_symlinks(output_dir)
    _require(not output_dir.exists(), f"Refusing to overwrite existing output directory: {output_dir}")

    catalog = load_story_catalog(root)
    report = _read_strict_json_dict(Path(report_path), MAX_REPORT_BYTES, "playwright-report")
    cases: list[dict[str, object]] = []
    _walk_suites(report.get("suites"), (), None, 0, cases)
    _require(bool(cases), "Playwright JSON report contained zero tests")
    _validate_stories(cases, catalog, require_stories)

    results_dir = output_dir / "allure-results"
    results_dir.mkdir(parents=True)
    run_url = f"https://github.com/{repository}/actions/runs/{job_run}"

    counts = {"passed": 0, "failed": 0, "broken": 0, "skipped": 0}
    story_counts: dict[str, int] = {}
    seen_names: dict[str, int] = {}

    for case in cases:
        key = f"{case['spec']}::{case['title']}"
        occurrence = seen_names.get(key, 0) + 1
        seen_names[key] = occurrence
        record = _build_allure_record(case, occurrence, catalog, job_run, attempt, run_url)
        status = str(case["status"])
        counts[status] = counts.get(status, 0) + 1
        for story_id in case["stories"]:  # type: ignore[union-attr]
            story_counts[story_id] = story_counts.get(story_id, 0) + 1
        _write_json(results_dir / f"{record['uuid']}-result.json", record)

    overall_status = "passed" if counts["failed"] == 0 and counts["broken"] == 0 else "failed"
    summary: dict[str, object] = {
        "schema": SCHEMA,
        "status": overall_status,
        "passed": counts["passed"],
        "failed": counts["failed"],
        "broken": counts["broken"],
        "skipped": counts["skipped"],
        "total": len(cases),
        "stories": {
            story_id: {"title": catalog[story_id], "tests": count}
            for story_id, count in sorted(story_counts.items())
        },
        "source_sha": sha,
        "job_run_id": int(job_run),
        "job_attempt": int(attempt),
        "run_url": run_url,
        "generated_at": datetime.now(timezone.utc).isoformat(),
    }
    _write_json(output_dir / "web-e2e-status.json", summary)
    return summary


def _validate_web_result_record(record: dict[str, object], filename: str) -> None:
    required_keys = {"uuid", "historyId", "testCaseId", "fullName", "name", "status", "stage", "labels"}
    _require(required_keys.issubset(record.keys()), f"Missing required Allure fields in {filename}")
    _require(record["stage"] == "finished", f"Unexpected Allure stage in {filename}")
    _require(record["status"] in ("passed", "failed", "broken", "skipped"), f"Invalid status in {filename}")
    labels = record["labels"]
    _require(isinstance(labels, list), f"Invalid labels in {filename}")
    assert isinstance(labels, list)
    has_parent = any(
        isinstance(item, dict) and item.get("name") == "parentSuite" and item.get("value") == "Web E2E"
        for item in labels
    )
    _require(has_parent, f"Result file does not belong to Web E2E parentSuite: {filename}")
    _require("attachments" not in record, f"Raw attachments are forbidden in public Allure results: {filename}")


def _update_site_index(index_path: Path, web_status: dict[str, object]) -> None:
    _check_no_symlinks(index_path)
    _require(index_path.is_file(), f"Missing staged site index.html: {index_path}")
    page = index_path.read_text(encoding="utf-8", errors="strict")
    passed = int(web_status["passed"])  # type: ignore[arg-type]
    total = int(web_status["total"])  # type: ignore[arg-type]
    status = html.escape(str(web_status["status"]))
    stories = web_status.get("stories")
    story_count = len(stories) if isinstance(stories, dict) else 0
    snippet = (
        f"<p>Web E2E (Playwright): {status} — {passed}/{total} tests across {story_count} stories "
        "· <a href='web-e2e-status.json'>Web E2E JSON</a></p>"
    )
    if "web-e2e-status.json" in page:
        return
    if "</html>" in page:
        updated = page.replace("</html>", snippet + "</html>", 1)
    else:
        updated = page + snippet
    index_path.write_text(updated, encoding="utf-8")


def _non_negative_int(value: object, label: str) -> int:
    _require(type(value) is int and value >= 0, f"Invalid non-negative integer for {label}")
    assert isinstance(value, int)
    return value


def _update_site_badge(badge_path: Path, k6_status: dict[str, object], web_status: dict[str, object]) -> None:
    _check_no_symlinks(badge_path)
    k6_passed = _non_negative_int(k6_status.get("passed"), "k6.passed")
    k6_expected = _non_negative_int(k6_status.get("expected"), "k6.expected")
    web_passed = _non_negative_int(web_status.get("passed"), "web.passed")
    web_total = _non_negative_int(web_status.get("total"), "web.total")
    total_passed = k6_passed + web_passed
    total_expected = k6_expected + web_total
    k6_state = k6_status.get("status")
    web_state = web_status.get("status")
    both_ok = k6_state == "passed" and web_state == "passed"
    if both_ok:
        message = f"{total_passed}/{total_expected}"
    else:
        overall = k6_state if k6_state != "passed" and isinstance(k6_state, str) else (
            web_state if isinstance(web_state, str) else "failed"
        )
        message = f"{overall} ({total_passed}/{total_expected})"
    _write_json(badge_path, {
        "schemaVersion": 1,
        "label": "E2E",
        "message": message,
        "color": "brightgreen" if both_ok else "red",
        "cacheSeconds": 300,
    })


def merge(site_dir: Path, web_allure_dir: Path) -> dict[str, object]:
    """Merge sanitized Web E2E Allure results into a staged k6 E2E site directory."""
    site_dir = Path(site_dir)
    web_allure_dir = Path(web_allure_dir)
    _check_no_symlinks(site_dir)
    _check_no_symlinks(web_allure_dir)

    site_results = site_dir / "allure-results"
    web_results = web_allure_dir / "allure-results"
    _require(site_results.is_dir(), f"Missing k6 allure-results directory: {site_results}")
    _require(web_results.is_dir(), f"Missing Web E2E allure-results directory: {web_results}")

    k6_status = _read_strict_json_dict(site_dir / "status.json", MAX_RESULT_FILE_BYTES, "k6-status")
    web_status = _read_strict_json_dict(web_allure_dir / "web-e2e-status.json", MAX_RESULT_FILE_BYTES, "web-status")
    _require(web_status.get("schema") == SCHEMA, "Unexpected Web E2E status schema")
    _require(
        isinstance(k6_status.get("source_sha"), str) and k6_status["source_sha"] == web_status.get("source_sha"),
        "Web E2E source SHA does not match k6 E2E report source SHA",
    )

    entries = sorted(web_results.iterdir())
    _require(0 < len(entries) <= MAX_WEB_RESULTS, "Invalid Web E2E Allure result count")
    validated_files: list[tuple[Path, str]] = []
    for entry in entries:
        _check_no_symlinks(entry)
        _require(entry.is_file() and RESULT_FILENAME_RE.fullmatch(entry.name) is not None,
                 f"Unexpected file in Web E2E allure-results: {entry.name}")
        target = site_results / entry.name
        _require(not target.exists(), f"Filename collision in allure-results: {entry.name}")
        parsed = _read_strict_json_dict(entry, MAX_RESULT_FILE_BYTES, entry.name)
        _validate_web_result_record(parsed, entry.name)
        validated_files.append((entry, entry.name))

    for source_file, filename in validated_files:
        shutil.copyfile(source_file, site_results / filename)
    shutil.copyfile(web_allure_dir / "web-e2e-status.json", site_dir / "web-e2e-status.json")
    _update_site_index(site_dir / "index.html", web_status)
    _update_site_badge(site_dir / "badge.json", k6_status, web_status)

    stale_html = site_dir / "allure"
    if stale_html.exists():
        _check_no_symlinks(stale_html)
        _require(stale_html.is_dir(), f"Expected directory at {stale_html}")
        shutil.rmtree(stale_html)

    return {
        "merged_results": len(validated_files),
        "web_status": web_status["status"],
        "source_sha": web_status["source_sha"],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    proj = subparsers.add_parser("project", help="Project Playwright JSON report to sanitized Allure results")
    proj.add_argument("--root", type=Path, default=Path("."))
    proj.add_argument("--report", type=Path, required=True)
    proj.add_argument("--output", type=Path, required=True)
    proj.add_argument("--repository", required=True)
    proj.add_argument("--job-run", required=True)
    proj.add_argument("--attempt", required=True)
    proj.add_argument("--sha", required=True)
    proj.add_argument("--require-stories", action="store_true", default=False)

    mrg = subparsers.add_parser("merge", help="Merge sanitized Web E2E Allure results into staged k6 site")
    mrg.add_argument("--site", type=Path, required=True)
    mrg.add_argument("--web-allure", type=Path, required=True)

    args = parser.parse_args(argv)
    if args.command == "project":
        summary = project(
            root=args.root,
            report_path=args.report,
            output_dir=args.output,
            repository=args.repository,
            job_run=args.job_run,
            attempt=args.attempt,
            sha=args.sha,
            require_stories=args.require_stories,
        )
        print(
            f"Projected {summary['total']} Web E2E tests ({summary['passed']} passed, "
            f"{summary['failed']} failed, {summary['skipped']} skipped) across "
            f"{len(summary['stories'])} stories."
        )
        return 0
    result = merge(site_dir=args.site, web_allure_dir=args.web_allure)
    print(f"Merged {result['merged_results']} Web E2E Allure result files for SHA {result['source_sha']}.")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except WebAllureError as exc:
        print(f"web_allure error: {exc}", file=sys.stderr)
        raise SystemExit(1) from None
