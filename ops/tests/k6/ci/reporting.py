"""Public E2E projection: declared checks, no raw attachments or invented timing."""
import argparse
from datetime import datetime, timezone
import hashlib
import html
import json
import os
from pathlib import Path
import re
import tarfile
import urllib.request
import uuid

from artifacts import positive as positive_int, resolve_job_attempt
from binaries import ROLES, Refused, require, sha, strict_json
from campaign import SHARDS, shard_cases
import evidence
from campaign_browser import accept_result

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[3]
BACKLOG_TASKS_DIR = REPO_ROOT / "obsidian/AI FOR ALL/projects/aiforall/product-backlog/tasks"
FRONTMATTER_ID_RE = re.compile(r"^id:\s*(STORY-[0-9]+(?:\.[0-9]+)*)\s*$", re.MULTILINE)
FRONTMATTER_TITLE_RE = re.compile(r"^title:\s*(.+?)\s*$", re.MULTILINE)
CASE_STORIES = {
    "iam-health": ("Platform & Transport", ("STORY-020",)),
    "edge-request-limits": ("Platform & Transport", ("STORY-040", "STORY-040.01")),
    "auth-envoy-san-good": ("Platform & Transport", ("STORY-020",)),
    "auth-envoy-san-bad": ("Platform & Transport", ("STORY-020",)),
    "auth-envoy-san-restored": ("Platform & Transport", ("STORY-020",)),
    "auth-browser-signup-setup": ("Account & Authentication", ("STORY-001",)),
    "iam-request-shape": ("Account & Authentication", ("STORY-040.01",)),
    "auth-browser-password-binding": ("Account & Authentication", ("STORY-002", "STORY-010.01", "STORY-022.02")),
    "auth-browser-recovery-cutoff": ("Account & Authentication", ("STORY-003", "STORY-003.03")),
    "auth-shared-nat-admission": ("Account & Authentication", ("STORY-040", "STORY-040.01")),
    "auth-browser-totp": ("Account & Authentication", ("STORY-004",)),
    "auth-provider-link-email": ("Account & Authentication", ("STORY-005", "STORY-005.01", "STORY-005.02")),
    "auth-oauth-browser": ("Account & Authentication", ("STORY-006", "STORY-007")),
    "auth-profile-email-request": ("Account & Authentication", ("STORY-008",)),
    "auth-profile-email-confirm": ("Account & Authentication", ("STORY-008",)),
    "auth-browser-logout": ("Account & Authentication", ("STORY-011",)),
    "work-connect-browser": ("Enterprise Identity & Directory", ("STORY-024.01", "STORY-040.01")),
    "auth-work-organizations": ("Enterprise Identity & Directory", ("STORY-024.02",)),
    "auth-work-ad-contract": ("Samba AD, Kerberos browser sign-in and interactive fallback", (
        "STORY-025", "STORY-025.01", "STORY-028", "STORY-028.01", "STORY-029", "STORY-029.02")),
    "auth-organization-custody": ("Organization data protection", (
        "STORY-032", "STORY-032.02", "STORY-032.03", "STORY-033", "STORY-033.01",
        "STORY-034", "STORY-034.01", "STORY-035", "STORY-035.01")),
    "auth-instant-revocation": ("Authorization & Instant Revocation", ("STORY-039", "STORY-039.02")),
    "auth-account-lifecycle": ("Account Lifecycle & Responsibility Transfer", (
        "STORY-015", "STORY-016", "STORY-017", "STORY-018", "STORY-019")),
    "auth-work-ldap": ("Enterprise Identity & Directory", (
        "STORY-024", "STORY-025", "STORY-025.01", "STORY-026", "STORY-026.01",
        "STORY-027", "STORY-027.01", "STORY-029", "STORY-029.02", "STORY-029.03",
        "STORY-030", "STORY-030.01", "STORY-031", "STORY-031.01")),
}
CORRELATION = dict(**evidence.OAUTH_CORRELATION, san_delta=1, restoration="PASS",
                     browser_logout=evidence.BROWSER_LOGOUT_CORRELATION,
                     password_binding=evidence.PASSWORD_BINDING_CORRELATION,
                     browser_recovery=evidence.BROWSER_RECOVERY_CORRELATION,
                     custody=evidence.CUSTODY_CORRELATION,
                      link_email=evidence.LINK_EMAIL_CORRELATION,
                      ad_contract=evidence.AD_CORRELATION,
                     work_connect=evidence.WORK_CONNECT_CORRELATION, ldap=evidence.LDAP_CORRELATION)
K6_THRESHOLDS_FAILED = 99


def read(path):
    try:
        path = Path(path)
        if (path.is_symlink() or any(parent.is_symlink() for parent in path.parents)
                or not path.is_file() or path.stat().st_size > evidence.SUMMARY_LIMIT):
            return None
        value = evidence.strict_json(path.read_bytes())
        return value if isinstance(value, dict) else None
    except (OSError, ValueError):
        return None


def write(path, value):
    path.write_text(json.dumps(value, sort_keys=True), encoding="utf-8")


def story_titles():
    titles = {}
    if not BACKLOG_TASKS_DIR.is_dir() or BACKLOG_TASKS_DIR.is_symlink():
        return titles
    for entry in sorted(BACKLOG_TASKS_DIR.glob("story-*.md")):
        if entry.is_symlink() or not entry.is_file() or entry.stat().st_size > 256 * 1024:
            continue
        try:
            text = entry.read_text(encoding="utf-8", errors="strict")
        except (OSError, UnicodeError):
            continue
        parts = text.split("---", 2)
        if not text.startswith("---") or len(parts) < 3:
            continue
        id_match = FRONTMATTER_ID_RE.search(parts[1])
        title_match = FRONTMATTER_TITLE_RE.search(parts[1])
        if id_match and title_match:
            raw_title = title_match.group(1).strip()
            if len(raw_title) >= 2 and raw_title[0] == raw_title[-1] and raw_title[0] in ("'", '"'):
                raw_title = raw_title[1:-1].strip()
            titles[id_match.group(1)] = raw_title
    return titles


def case_behavior_labels(case, titles):
    epic, stories = CASE_STORIES.get(case, ("Platform & Transport", ()))
    labels = [
        dict(name="epic", value=epic),
        dict(name="feature", value=case),
        dict(name="tag", value="k6-e2e"),
    ]
    for story_id in stories:
        title = titles.get(story_id)
        labels.append(dict(name="story", value=f"{story_id} — {title}" if title else story_id))
        labels.append(dict(name="tag", value=story_id))
    return labels


def check_counts(counts):
    return f"{counts['passes']} passed, {counts['fails']} failed"


def validated_failure_statuses(case, raw):
    """Return strictly bounded {declared_check: http_status_int} for diagnostic reporting."""
    if not isinstance(raw, dict) or case not in evidence.CASES:
        return {}
    declared = evidence.CASES[case][1]
    clean = {}
    for name, code in raw.items():
        if name in declared and type(code) is int and (code == 0 or 100 <= code <= 599):
            clean[name] = code
    return clean


def failure_details(case, process, run_id):
    if not isinstance(process, dict):
        return None
    skipped_prereq = process.get("skipped_due_to_prerequisite")
    if isinstance(skipped_prereq, str) and skipped_prereq in evidence.CASES:
        return f"{case}: skipped because prerequisite {skipped_prereq} failed", {}, False
    code = process.get("exit")
    status = process.get("summary_status")
    has_exit = type(code) is int and -255 <= code <= 255
    if not (has_exit and code != 0) and process.get("cleanup") is not False and status not in (
            "missing", "invalid", "not_collected", "captured"):
        return None
    message = f"{case}: k6 exit {code}" if has_exit else f"{case}: k6 exit unavailable"
    if has_exit and code == K6_THRESHOLDS_FAILED:
        message += " (thresholds not met)"
    observed = {}
    complete = False
    if status == "captured" and process.get("cleanup") is not True:
        status = "invalid"
    if status == "captured":
        try:
            summary = evidence.inspect_failed_summary(process.get("failed_summary"), run_id, case)
        except evidence.EvidenceError:
            status = "invalid"
        else:
            observed = summary["checks"]
            expected_reqs = evidence.CATALOG[case]["requests"]
            complete = (summary["started"] == summary["completed"] == summary["iterations"] == 1
                        and summary["requests"] == expected_reqs)
            counter_parts = []
            for key in ("started", "completed", "iterations", "requests"):
                val = summary[key] if summary[key] is not None else "unavailable"
                if key == "requests" and summary[key] is not None and summary[key] != expected_reqs:
                    counter_parts.append(f"requests={val} (expected {expected_reqs})")
                else:
                    counter_parts.append(f"{key}={val}")
            counters = ", ".join(counter_parts)
            statuses = validated_failure_statuses(case, process.get("check_failure_statuses"))
            failed_items = [
                f"{name} (HTTP {statuses[name]})" if name in statuses else name
                for name in sorted(observed) if observed[name]["fails"]
            ]
            failed = ", ".join(failed_items)
            message += f"; {counters}; failed checks: {failed or 'none observed'}"
            message += f"; observed checks: {len(observed)}/{len(evidence.CASES[case][1])}"
            account_status = process.get("activation_account_status")
            if (case == "auth-browser-totp" and observed.get("existing-session-survives-activation", {}).get("fails")
                    and type(account_status) is int and (account_status == 0 or 100 <= account_status <= 599)):
                message += f"; activation_account_status={account_status}"
    if status != "captured":
        state = {"missing": "missing", "invalid": "invalid", "not_collected": "not collected"}.get(
            status if isinstance(status, str) else None, "unavailable")
        message += f"; diagnostic summary {state}"
    for key, label in (("cleanup", "child_cleanup"), ("sandbox", "sandbox"), ("renderer_observed", "renderer_observed")):
        if type(process.get(key)) is bool:
            message += f"; {label}={'yes' if process[key] else 'no'}"
    return message, observed, complete


def browser_passed(browser, run_id, *, case):
    """Each browser case must supply its own run-bound sandbox and cleanup verdict."""
    if not isinstance(browser, dict):
        return False
    try:
        observed = browser["result"]
        uid = observed["witnesses"][0]["uid"]
        raw = json.dumps(observed).encode()
        if case in (evidence.WORK_CONNECT_CASE, evidence.LDAP_CASE, evidence.AD_CASE):
            observed = accept_result(raw, run_id, uid, case=case)
        else:
            observed = accept_result(raw, run_id, uid)
        return (type(browser.get("container_exit")) is int and browser["container_exit"] == 0
                and browser.get("cleanup") == "PASS" and observed["exit"] == 0 and observed["cleanup"]
                and observed["sandbox"] and observed["renderer_observed"])
    except (ValueError, KeyError, IndexError, TypeError):
        return False


def project(source, destination, repository, job_run, attempt, harness_sha, target_sha, summary_path=None):
    require(re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository) is not None, "REPORT_REPOSITORY")
    require(all(re.fullmatch(r"[a-f0-9]{40}", value) for value in (harness_sha, target_sha)), "REPORT_SOURCE_SHA")
    require(all(re.fullmatch(r"[1-9][0-9]*", value) for value in (job_run, attempt)), "REPORT_RUN")
    source, destination = Path(source), Path(destination)
    require(not destination.exists(), "REPORT_OUTPUT_COLLISION")
    destination.mkdir(parents=True)
    results = destination / "allure-results"
    results.mkdir()
    report = read(source / "report.json") or {}
    provenance = read(source / "provenance.json") or {}
    run_id = report.get("run_id")
    case_run_ids = report.get("case_run_ids") if isinstance(report.get("case_run_ids"), dict) else {}
    source_ok = (provenance.get("harness_sha") == harness_sha and provenance.get("target_sha") == target_sha
                 and isinstance(run_id, str) and re.fullmatch(r"[a-f0-9]{32}", run_id) is not None)
    source_ok = source_ok and read(source / "selection.json") == evidence.selection_receipt(run_id, harness_sha, target_sha)
    if source_ok and case_run_ids:
        source_ok = (set(case_run_ids) == set(evidence.CASES)
                     and all(isinstance(cid, str) and re.fullmatch(r"[a-f0-9]{32}", cid) is not None
                             for cid in case_run_ids.values()))
    processes = read(source / "processes.json") or {}
    accepted = {}
    if source_ok:
        for case in evidence.CASES:
            value = read(source / "cases" / (case + ".json"))
            case_rid = case_run_ids.get(case, run_id)
            try:
                process = processes.get(case)
                if value is not None and isinstance(process, dict) and process.get("cleanup") is True:
                    accepted[case] = evidence.accept_summary(json.dumps(value).encode(), case_rid, case, process.get("exit"))
            except ValueError:
                pass
    cleanup = read(source / "cleanup.json") or {}
    browser = read(source / "browser.json") or {}
    browser_ok = (browser_passed(browser, case_run_ids.get("auth-oauth-browser", run_id), case="auth-oauth-browser")
                  and browser_passed(browser.get("work_connect"),
                                     case_run_ids.get(evidence.WORK_CONNECT_CASE, run_id),
                                     case=evidence.WORK_CONNECT_CASE)
                  and browser_passed(browser.get("ldap"),
                                     case_run_ids.get(evidence.LDAP_CASE, run_id),
                                     case=evidence.LDAP_CASE)
                  and browser_passed(browser.get("ad_contract"),
                                     case_run_ids.get(evidence.AD_CASE, run_id),
                                     case=evidence.AD_CASE))
    correlation = read(source / "correlation.json")
    correlation_ok = (correlation == CORRELATION
                      and all(evidence.integer(value) for value in correlation["work_connect"].values())
                      and all(evidence.integer(value) for value in correlation["ldap"].values())
                      and all(evidence.integer(value) for value in correlation["ad_contract"].values())
                      and all(evidence.integer(value) for value in correlation["custody"].values())
                      and all(evidence.integer(value) for value in correlation["browser_logout"].values())
                      and all(evidence.integer(value) for value in correlation["password_binding"].values())
                      and all(evidence.integer(value) for value in correlation["link_email"].values()))
    all_cases_accepted = source_ok and len(accepted) == len(evidence.CASES)
    link_state_failed = all_cases_accepted and report.get("diagnostic") == "LINK_EMAIL_DATABASE_EFFECTS"
    parent_ok = (all_cases_accepted and report.get("verdict") == "PASS"
        and report.get("cleanup") == "PASS" and report.get("restoration") == "PASS"
        and report.get("completed_cases") == list(evidence.CASES)
        and cleanup.get("status") == "PASS" and type(cleanup.get("owned_running")) is int
        and cleanup["owned_running"] == 0 and cleanup.get("errors") == []
        and correlation_ok and browser_ok
        and all(isinstance(processes.get(case), dict) and type(processes[case].get("exit")) is int and processes[case]["exit"] == 0
                and processes[case].get("cleanup") is True for case in evidence.CASES))
    passed = sum(len(value["checks"]) for value in accepted.values())
    status = "passed" if parent_ok else "failed" if source_ok else "incomplete"
    run_url = f"https://github.com/{repository}/actions/runs/{job_run}"
    failures = {}
    if source_ok:
        for case in evidence.CASES:
            if case in accepted:
                continue
            details = failure_details(case, processes.get(case), case_run_ids.get(case, run_id))
            if details:
                failures[case] = details
            elif report.get("verdict") == "FAIL" and (
                    report.get("stage") == "scenario:" + case
                    or case in (report.get("failed_stages") or ())):
                failures[case] = (f"{case}: scenario did not complete; no process evidence available", {}, False)
    run_link = [dict(name="GitHub Actions run", type="link", url=run_url)]
    expected = sum(len(record["checks"]) for record in evidence.CATALOG.values())
    categories = set()
    if not parent_ok:
        if not source_ok:
            categories.add("incomplete")
        if cleanup.get("status") == "FAIL" or report.get("restoration") == "FAIL" or any(
                isinstance(process, dict) and process.get("cleanup") is False for process in processes.values()):
            categories.add("cleanup")
        if link_state_failed:
            categories.add("functional")
        elif (all_cases_accepted
                and (not correlation_ok or not browser_ok
                     or report.get("restoration") not in ("PASS", "FAIL")
                      or (report.get("verdict") != "PASS" and cleanup.get("status") == "PASS"
                          and report.get("restoration") == "PASS"))):
            categories.add("infrastructure")
        if cleanup.get("status") not in ("PASS", "FAIL"):
            categories.add("incomplete")
    for case in evidence.CASES:
        if case not in accepted:
            _, observed, complete = failures.get(case, ("", {}, False))
            if not complete or any(observed.get(name) != {"passes": 1, "fails": 0}
                                   and not observed.get(name, {}).get("fails") for name in evidence.CASES[case][1]):
                categories.add("incomplete")
            for name, counts in observed.items():
                if counts["fails"]:
                    categories.add(evidence.CATALOG[case]["checks"][name])
            process = processes.get(case)
            if (isinstance(process, dict) and type(process.get("exit")) is int
                    and process["exit"] not in (0, K6_THRESHOLDS_FAILED)
                    and not any(counts["fails"] for counts in observed.values())):
                categories.add("infrastructure")
    if source_ok and report.get("verdict") == "FAIL" and not categories - {"incomplete"}:
        stage = report.get("stage")
        if isinstance(stage, str) and not stage.startswith("scenario:"):
            categories.add("infrastructure")
    metric = dict(schema="aiforall.e2e-status/v1", status=status, passed=passed, expected=expected,
        unproven=expected - passed, source_sha=target_sha, harness_sha=harness_sha,
        failure_categories=sorted(categories),
        job_run_id=int(job_run), job_attempt=int(attempt), run_url=run_url,
        generated_at=datetime.now(timezone.utc).isoformat())
    write(destination / "status.json", metric)
    write(destination / "badge.json", dict(schemaVersion=1, label="E2E", message=f"{passed}/{expected}" if parent_ok else f"{status} ({passed}/{expected})",
                                          color="brightgreen" if parent_ok else "red", cacheSeconds=300))
    titles = story_titles()
    for case, (_, checks, _) in evidence.CASES.items():
        behavior = case_behavior_labels(case, titles)
        for check in sorted(checks):
            key = case + "." + check
            identity = str(uuid.uuid5(uuid.NAMESPACE_URL, job_run + ":" + attempt + ":" + key))
            stable_id = hashlib.sha256(key.encode()).hexdigest()
            value = dict(uuid=identity, historyId=stable_id, testCaseId=stable_id, fullName=key,
                         name=check, status="passed" if case in accepted else "broken", stage="finished",
                         labels=[dict(name="parentSuite", value="E2E"), dict(name="suite", value=case), *behavior])
            if case not in accepted:
                category = "incomplete"
                message = "Named check not proven by a valid same-source phase summary"
                if case in failures:
                    detail, observed, _ = failures[case]
                    counts = observed.get(check)
                    if counts is None:
                        message = detail + "; no observation for this check"
                    else:
                        message = detail + "; check counts: " + check_counts(counts)
                        if counts["fails"]:
                            value["status"] = "failed"
                            category = evidence.CATALOG[case]["checks"][check]
                value["labels"].append(dict(name="failureCategory", value=category))
                value["statusDetails"] = dict(message=message)
                value["links"] = run_link
            write(results / (identity + "-result.json"), value)
    identity = str(uuid.uuid5(uuid.NAMESPACE_URL, job_run + ":" + attempt + ":campaign-contract"))
    parent = dict(uuid=identity, historyId="aiforall-e2e-parent-contract",
        testCaseId=hashlib.sha256(b"aiforall-e2e-parent-contract").hexdigest(),
        fullName="E2E.parent-contract", name="Parent deltas, TLS restoration, sandbox and cleanup",
        status="passed" if parent_ok else "broken", stage="finished",
        labels=[dict(name="parentSuite", value="E2E"), dict(name="suite", value="Campaign contract")])
    if not parent_ok:
        parent_category = next((name for name in ("cleanup", "infrastructure") if name in categories),
                               "functional" if link_state_failed else "incomplete")
        fallback = ("LINK response checks completed, but persisted state did not match" if link_state_failed
                    else "Campaign contract not proven; no scenario failure details available")
        parent["labels"].append(dict(name="failureCategory", value=parent_category))
        parent["statusDetails"] = dict(message="\n".join(detail for detail, _, _ in failures.values()) or fallback)
        parent["links"] = run_link
    write(results / (identity + "-result.json"), parent)
    write(results / "executor.json", dict(name="GitHub Actions", type="github", buildName=f"E2E {job_run}/{attempt}",
        buildOrder=int(job_run), buildUrl=run_url))
    (results / "environment.properties").write_text(f"applications={target_sha}\nharness={harness_sha}\n", encoding="ascii")
    page = ("<!doctype html><html lang='en'><meta charset='utf-8'><title>AIForAll E2E</title>"
        "<style>body{font:18px system-ui;max-width:850px;margin:4rem auto;padding:1rem}code{font-size:14px}</style>"
        f"<h1>AIForAll — E2E {html.escape(status)}</h1><p>{passed}/{expected} declared checks proven.</p>"
        "<p>The parent contract is evaluated separately: all checks passing is insufficient if correlation, sandbox or cleanup fails.</p>"
        f"<p><a href='allure/'>Allure report</a> · <a href='{run_url}'>GitHub run</a> · <a href='status.json'>JSON metrics</a></p>"
        f"<p>Applications: <code>{target_sha}</code><br>Harness: <code>{harness_sha}</code></p>"
        f"<p>Latest published run, not code coverage. Allure contains {expected} declared checks and a distinct parent contract."
        " Timings and test history are not invented.</p></html>")
    (destination / "index.html").write_text(page, encoding="utf-8")
    (destination / ".nojekyll").write_text("", encoding="ascii")
    for case, (detail, observed, _) in failures.items():
        print("E2E failure: " + detail)
        statuses = validated_failure_statuses(
            case, (processes.get(case) or {}).get("check_failure_statuses") if isinstance(processes.get(case), dict) else None
        )
        for check, counts in sorted(observed.items()):
            suffix = f" (HTTP {statuses[check]})" if counts.get("fails") and check in statuses else ""
            print(f"E2E observation: {case}.{check}: {check_counts(counts)}{suffix}")
    if summary_path:
        with Path(summary_path).open("a", encoding="utf-8") as stream:
            stream.write(f"## E2E : {status} — {passed}/{expected} checks\n\nApplications `{target_sha}` ; harness `{harness_sha}`.\n\n"
                         f"[Run]({run_url}) · [Public reports](https://{repository.split('/')[0].lower()}.github.io/{repository.split('/')[1]}/)\n")
            for case, (detail, observed, _) in failures.items():
                stream.write("\n- " + detail + "\n")
                statuses = validated_failure_statuses(
                    case, (processes.get(case) or {}).get("check_failure_statuses") if isinstance(processes.get(case), dict) else None
                )
                for check, counts in sorted(observed.items()):
                    suffix = f" (HTTP {statuses[check]})" if counts.get("fails") and check in statuses else ""
                    stream.write(f"  - `{check}`: {check_counts(counts)}{suffix}\n")
    return metric


def install_allure(directory):
    pin = json.loads((HERE / "allure.lock.json").read_text())
    version = pin["version"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) is not None
            and pin["url"] == f"https://github.com/allure-framework/allure2/releases/download/{version}/allure-{version}.tgz"
            and re.fullmatch(r"[a-f0-9]{64}", pin["sha256"]) is not None, "ALLURE_PIN")
    directory = Path(directory)
    require(directory.is_absolute() and not directory.exists(), "ALLURE_OUTPUT_COLLISION")
    directory.mkdir(mode=0o700)
    archive = directory / "allure.tgz"
    with urllib.request.urlopen(pin["url"], timeout=60) as response, archive.open("xb") as target:
        total = 0
        while block := response.read(1024 * 1024):
            total += len(block)
            require(total <= pin["bytes"], "ALLURE_SIZE")
            target.write(block)
    require(total == pin["bytes"] and sha(archive) == pin["sha256"], "ALLURE_HASH")
    with tarfile.open(archive, "r:gz") as bundle:
        members = bundle.getmembers()
        require(len(members) <= 4096 and sum(member.size for member in members) <= 160 * 1024**2
                and all((member.isfile() or member.isdir()) and not member.name.startswith("/")
                        and ".." not in Path(member.name).parts
                        and Path(member.name).parts[0] == "allure-" + version for member in members), "ALLURE_ARCHIVE")
        bundle.extractall(directory, members=members, filter="data")
    return directory / ("allure-" + version) / "bin/allure"


def valid_shard_provenance(value):
    """Each runner admits its own images from the same five verified bundles."""
    def digest(text, pattern=r"sha256:[a-f0-9]{64}"):
        return isinstance(text, str) and re.fullmatch(pattern, text) is not None

    def positive(number):
        return type(number) is int and number > 0

    images, inputs = value.get("images"), value.get("inputs")
    if not (isinstance(images, dict) and images.keys() == ROLES.keys()
            and all(digest(item) for item in images.values())
            and all(digest(value.get(k), r"[a-f0-9]{40}") for k in ("sdk_sha", "packaging_sha"))
            and isinstance(value.get("tools"), dict) and value["tools"]
            and isinstance(inputs, dict) and set(inputs) == {"run_id", "attempt", "artifacts", "inputs_sha256"}
            and positive(inputs["run_id"]) and positive(inputs["attempt"])
            and digest(inputs["inputs_sha256"], r"[a-f0-9]{64}")):
        return False
    artifacts = inputs["artifacts"]
    return (isinstance(artifacts, dict) and set(artifacts) == {*ROLES, "web"}
            and all(isinstance(item, dict) and set(item) == {"id", "digest"}
                    and positive(item["id"]) and digest(item["digest"]) for item in artifacts.values())
            and len({item["id"] for item in artifacts.values()}) == len(artifacts))


def resolve_shard_attempts(jobs, *, run_id, current_attempt):
    """Resolve each Kind shard's latest actual execution attempt (<= current_attempt)."""
    attempts = {}
    for shard_name in SHARDS:
        suffix = f"k6 Kind shard ({shard_name}); no Cargo"
        try:
            attempts[shard_name] = resolve_job_attempt(
                jobs,
                lambda job, expected=suffix: isinstance(job.get("name"), str)
                and (job["name"] == expected or job["name"].endswith(" / " + expected)),
                run_id=run_id,
                current_attempt=current_attempt,
                allow_failure=True,
                missing_error="SHARD_JOB_MISSING",
            )
        except Refused:
            pass
    return attempts


def merge_shards(shards_root, destination, harness_sha, target_sha, *, run_id=None, shard_attempts=None):
    """Aggregate public outputs from the closed sharded Kind campaign without mutating raw receipts."""
    require(all(re.fullmatch(r"[a-f0-9]{40}", value or "") for value in (harness_sha, target_sha)),
            "MERGE_SOURCE_SHA")
    shards_root, destination = Path(shards_root), Path(destination)
    require(not destination.exists(), "MERGE_OUTPUT_COLLISION")
    destination.mkdir(parents=True)
    cases_out = destination / "cases"
    cases_out.mkdir()

    shard_dirs = {}
    duplicate = False
    if shard_attempts is not None:
        require(type(run_id) is int and run_id > 0, "MERGE_RUN_ID")
        for shard_name, shard_attempt in shard_attempts.items():
            if shard_name not in SHARDS or type(shard_attempt) is not int or shard_attempt <= 0:
                continue
            candidate = shards_root / f"k6-e2e-shard-{shard_name}-{run_id}-{shard_attempt}"
            if candidate.is_dir() and not candidate.is_symlink():
                rep = read(candidate / "report.json")
                if isinstance(rep, dict) and rep.get("shard") == shard_name:
                    shard_dirs[shard_name] = candidate
    elif shards_root.is_dir() and not shards_root.is_symlink():
        for child in sorted(shards_root.iterdir()):
            if not child.is_dir() or child.is_symlink():
                continue
            rep = read(child / "report.json")
            shard_name = rep.get("shard") if isinstance(rep, dict) else None
            if shard_name in SHARDS:
                if shard_name in shard_dirs:
                    duplicate = True
                else:
                    shard_dirs[shard_name] = child

    canonical_run_id = None
    canonical_provenance = None
    shard_images = {}
    all_shards_valid = len(shard_dirs) == len(SHARDS) and not duplicate
    all_verdicts_pass = all_shards_valid
    all_cleanups_pass = all_shards_valid
    any_cleanup_fail = False
    cleanup_errors = []
    restoration = "NOT_RUN"
    completed_cases = []
    case_run_ids = {}
    merged_processes = {}
    merged_correlation = {}
    merged_browser = {}
    failed_stages = []
    first_non_scenario_stage = None
    first_diagnostic = None
    docker_lines = []
    browser_docker_lines = []

    for shard_name in SHARDS:
        s_dir = shard_dirs.get(shard_name)
        assigned = shard_cases(evidence.CATALOG, shard_name)
        if s_dir is None:
            all_shards_valid = False
            all_verdicts_pass = False
            all_cleanups_pass = False
            cleanup_errors.append(f"MISSING_SHARD_{shard_name.upper().replace('-', '_')}")
            continue
        s_report = read(s_dir / "report.json") or {}
        s_prov = read(s_dir / "provenance.json") or {}
        s_rid = s_report.get("run_id")
        s_sel = read(s_dir / "selection.json")
        s_valid = (
            isinstance(s_rid, str) and re.fullmatch(r"[a-f0-9]{32}", s_rid) is not None
            and s_rid not in case_run_ids.values() and valid_shard_provenance(s_prov)
            and s_prov.get("harness_sha") == harness_sha and s_prov.get("target_sha") == target_sha
            and s_sel == evidence.selection_receipt(s_rid, harness_sha, target_sha)
        )
        if not s_valid:
            all_shards_valid = False
            all_verdicts_pass = False
        else:
            shard_images[shard_name] = s_prov["images"]
            common = {k: s_prov[k] for k in (
                "harness_sha", "target_sha", "sdk_sha", "packaging_sha", "inputs", "tools")}
            if canonical_run_id is None:
                canonical_run_id = s_rid
                canonical_provenance = common
            elif common != canonical_provenance:
                all_shards_valid = False
                all_verdicts_pass = False
            for case in assigned:
                case_run_ids[case] = s_rid

        if s_report.get("verdict") != "PASS":
            all_verdicts_pass = False
            if first_diagnostic is None and s_report.get("diagnostic"):
                first_diagnostic = s_report["diagnostic"]
            stage = s_report.get("stage")
            if isinstance(stage, str):
                if stage.startswith("scenario:"):
                    failed_stages.append(stage.removeprefix("scenario:"))
                elif first_non_scenario_stage is None:
                    first_non_scenario_stage = stage

        s_cleanup = read(s_dir / "cleanup.json") or {}
        if (s_cleanup.get("status") == "PASS" and s_report.get("cleanup") == "PASS"
                and s_cleanup.get("owned_running") == 0 and s_cleanup.get("errors") == []):
            pass
        else:
            all_cleanups_pass = False
            if s_cleanup.get("status") == "FAIL" or s_report.get("cleanup") == "FAIL":
                any_cleanup_fail = True
            cleanup_errors.extend(s_cleanup.get("errors") or [f"SHARD_CLEANUP_{shard_name}"])

        if shard_name == "transport-oauth":
            restoration = s_report.get("restoration", "NOT_RUN")
        elif s_report.get("restoration") not in ("NOT_REQUIRED", "PASS"):
            restoration = "FAIL"

        s_completed = s_report.get("completed_cases")
        if isinstance(s_completed, list):
            for case in assigned:
                if case in s_completed:
                    completed_cases.append(case)

        s_procs = read(s_dir / "processes.json") or {}
        for case in assigned:
            if case in s_procs:
                merged_processes[case] = s_procs[case]
            case_file = s_dir / "cases" / f"{case}.json"
            case_val = read(case_file)
            if case_val is not None:
                write(cases_out / f"{case}.json", case_val)

        s_corr = read(s_dir / "correlation.json") or {}
        if shard_name == "transport-oauth":
            for key in ("san_delta", "restoration", *evidence.OAUTH_CORRELATION, "work_connect"):
                if key in s_corr:
                    merged_correlation[key] = s_corr[key]
        elif shard_name == "browser-account":
            for key in ("link_email",):
                if key in s_corr:
                    merged_correlation[key] = s_corr[key]
        elif shard_name == "browser-protection":
            for key in ("browser_recovery", "password_binding"):
                if key in s_corr:
                    merged_correlation[key] = s_corr[key]
        elif shard_name == "enterprise-custody":
            for key in ("browser_logout", "custody"):
                if key in s_corr:
                    merged_correlation[key] = s_corr[key]
        elif shard_name in ("enterprise-ldap", "enterprise-ad"):
            key = "ldap" if shard_name == "enterprise-ldap" else "ad_contract"
            if key in s_corr:
                merged_correlation[key] = s_corr[key]

        s_browser = read(s_dir / "browser.json") or {}
        if shard_name == "transport-oauth":
            for key in ("launcher", "image_id", "profile", "policy", "cleanup", "container_exit", "result", "work_connect"):
                if key in s_browser:
                    merged_browser[key] = s_browser[key]
        elif shard_name in ("enterprise-ldap", "enterprise-ad"):
            key = "ldap" if shard_name == "enterprise-ldap" else "ad_contract"
            if key in s_browser:
                merged_browser[key] = s_browser[key]

        for jsonl_name, bucket in (("docker-resources.jsonl", docker_lines),
                                   ("browser-docker-resources.jsonl", browser_docker_lines)):
            jpath = s_dir / jsonl_name
            if jpath.is_file() and not jpath.is_symlink() and jpath.stat().st_size < 2 * 1024 ** 2:
                bucket.extend(
                    line for line in jpath.read_text(encoding="utf-8", errors="strict").splitlines()
                    if line.strip()
                )

    ordered_completed = [case for case in evidence.CASES if case in set(completed_cases)]
    cleanup_status = "PASS" if all_cleanups_pass else ("FAIL" if any_cleanup_fail else "NOT_RUN")
    merged_cleanup = {
        "status": cleanup_status,
        "owned_running": 0 if all_cleanups_pass else None,
        "errors": [] if all_cleanups_pass else cleanup_errors,
    }
    write(destination / "cleanup.json", merged_cleanup)
    if canonical_provenance is not None and all_shards_valid:
        write(destination / "provenance.json", {**canonical_provenance, "shard_images": shard_images})
        write(destination / "selection.json",
              evidence.selection_receipt(canonical_run_id, harness_sha, target_sha))
    write(destination / "processes.json", merged_processes)
    write(destination / "browser.json", merged_browser)
    if merged_correlation:
        write(destination / "correlation.json", merged_correlation)
    (destination / "docker-resources.jsonl").write_text(
        ("\n".join(docker_lines) + "\n") if docker_lines else "", encoding="utf-8"
    )
    (destination / "browser-docker-resources.jsonl").write_text(
        ("\n".join(browser_docker_lines) + "\n") if browser_docker_lines else "", encoding="utf-8"
    )
    all_case_files_present = (
        ordered_completed == list(evidence.CASES)
        and all((cases_out / f"{case}.json").is_file() for case in evidence.CASES)
    )
    merged_report = {
        "version": 1,
        "run_id": canonical_run_id if all_shards_valid else None,
        "case_run_ids": case_run_ids if all_shards_valid else {},
        "verdict": "PASS" if (
            all_shards_valid and all_verdicts_pass and all_cleanups_pass
            and restoration == "PASS" and all_case_files_present
        ) else "FAIL",
        "diagnostic": first_diagnostic,
        "restoration": restoration,
        "completed_cases": ordered_completed,
        "cleanup": cleanup_status,
        "stage": first_non_scenario_stage or (f"scenario:{failed_stages[0]}" if failed_stages else None),
        "failed_stages": failed_stages,
    }
    write(destination / "report.json", merged_report)
    return merged_report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("project", "install-allure", "merge-shards"))
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--jobs", type=Path)
    parser.add_argument("--repository")
    parser.add_argument("--job-run")
    parser.add_argument("--attempt")
    parser.add_argument("--harness-sha")
    parser.add_argument("--target-sha")
    parser.add_argument("--summary", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "install-allure":
            print(install_allure(args.directory))
        elif args.action == "merge-shards":
            if args.jobs and args.job_run and args.attempt:
                run_id = positive_int(args.job_run)
                current_attempt = positive_int(args.attempt)
                pages = strict_json(args.jobs.read_bytes())
                require(isinstance(pages, list)
                        and all(isinstance(page, dict) and isinstance(page.get("jobs"), list) for page in pages),
                        "MERGE_JOBS_SCHEMA")
                jobs = [job for page in pages for job in page["jobs"]]
                shard_attempts = resolve_shard_attempts(jobs, run_id=run_id, current_attempt=current_attempt)
                merge_shards(args.source, args.directory, args.harness_sha, args.target_sha,
                             run_id=run_id, shard_attempts=shard_attempts)
            else:
                merge_shards(args.source, args.directory, args.harness_sha, args.target_sha)
        else:
            metric = project(args.source, args.directory, args.repository, args.job_run, args.attempt,
                             args.harness_sha, args.target_sha, args.summary)
            if os.environ.get("GITHUB_OUTPUT"):
                with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as stream:
                    stream.write(f"e2e_status={metric['status']}\n")
    except Exception:
        raise SystemExit("E2E public reporting refused; no raw input or exception exported") from None
