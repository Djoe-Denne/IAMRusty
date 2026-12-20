"""Admit complete Clippy evidence and report explicit selected CI outcomes."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import sys
import urllib.parse
import urllib.request
import zipfile

from pipeline import BUILD_JOBS, INTEGRATION_JOBS, INVENTORY, ROOT, SHA, evidence_identity, parse_execution_scope


HOSTED_E2E_JOBS = frozenset(("k6-e2e", "e2e-pages-stage", "e2e-pages"))
MAX_CLIPPY_ZIP = 128 * 1024 ** 2
CLIPPY_FILES = frozenset(("clippy-production.jsonl", "clippy-tests.jsonl", "clippy.json", "clippy-receipt.json"))


def clippy_packages(scope):
    if scope["full"]:
        return ["--workspace"]
    if scope["mode"] != "services":
        raise ValueError("Clippy is not part of the documentation-only scope")
    groups = {group for key in ("build", "integration") for group, enabled in scope[key].items()
              if enabled}
    return [arg for package in sorted({p for group in groups for p in INVENTORY["packages"][group]})
            for arg in ("-p", package)]


def complete_clippy_report(directory):
    directory = Path(directory)
    lanes = []
    for name in ("production", "tests"):
        raw = (directory / f"clippy-{name}.jsonl").read_bytes()
        messages = [json.loads(line) for line in raw.splitlines() if line.strip()]
        terminals = [message for message in messages if message.get("reason") == "build-finished"]
        if not messages or len(terminals) != 1 or terminals[0].get("success") is not True:
            raise ValueError("Missing or unsuccessful terminal Clippy compiler record")
        if messages[-1] != terminals[0]:
            raise ValueError("Clippy report continues after its terminal compiler record")
        lanes.append(raw)
    combined = (directory / "clippy.json").read_bytes()
    if combined != b"".join(lanes):
        raise ValueError("Combined Clippy report differs from its complete lanes")
    return combined


def clippy_evidence(directory, environment=os.environ, *, producer_attempt=None):
    combined = complete_clippy_report(directory)
    receipt = {
        "schema": "aiforall.ci-clippy/v1",
        "identity": evidence_identity(environment, producer_attempt=producer_attempt),
        "report_sha256": hashlib.sha256(combined).hexdigest(),
        "policy_sha256": hashlib.sha256((ROOT / ".cargo/config.toml").read_bytes()).hexdigest(),
        "toolchain_sha256": hashlib.sha256((ROOT / "rust-toolchain.toml").read_bytes()).hexdigest(),
    }
    if "CI_EXECUTION_SCOPE" in environment:
        receipt["package_args"] = clippy_packages(parse_execution_scope(environment["CI_EXECUTION_SCOPE"]))
    return receipt


def status(needs, *, event, ref):
    if needs.get("plan", {}).get("result") != "success":
        raise ValueError("CI scope was not established")
    selection = parse_execution_scope(needs["plan"]["outputs"]["selection"])
    if event != "pull_request" and (not selection["full"] or not all(selection["build"].values())):
        raise ValueError("Only PRs may use a reduced CI scope")
    expected = {"fmt", "plan", "clippy", "web-e2e", "web-coverage", "web-coverage-admission"}
    job_groups = {"build": BUILD_JOBS, "integration": INTEGRATION_JOBS}
    full_only = {"infra-static", "apparatus-p0"}
    all_lanes = set(BUILD_JOBS.values()) | set(INTEGRATION_JOBS.values()) | full_only | {"web"}
    if (needs["plan"]["outputs"].get("docs_only") == "true") != (selection["mode"] == "docs"):
        raise ValueError("Invalid documentation-only CI selection")
    if selection["mode"] == "docs":
        expected_skips = (expected - {"plan"}) | all_lanes | HOSTED_E2E_JOBS | {
            "dependency-review", "merge-coverage", "sonar",
        }
        unexpected = sorted(
            name for name in (expected_skips | set(needs)) - {"plan"}
            if needs.get(name, {}).get("result") != "skipped"
        )
        if unexpected:
            raise ValueError("Documentation-only jobs not skipped: " + ", ".join(unexpected))
        return "Documentation-only PR. Build, tests, Clippy, coverage and Sonar were NOT run."
    selected_lanes = {
        job for kind, groups in job_groups.items()
        for group, job in groups.items() if selection[kind][group]
    }
    if selection["full"]:
        selected_lanes.update(full_only)
    if selection["web"]:
        selected_lanes.add("web")
    if event == "pull_request" and selection["full"]:
        expected.add("dependency-review")
    elif needs.get("dependency-review", {}).get("result") != "skipped":
        raise ValueError("Out-of-scope dependency-review job was not skipped")
    expected.update(selected_lanes)
    unexpected = sorted(
        name for name in all_lanes - selected_lanes
        if needs.get(name, {}).get("result") != "skipped"
    )
    if unexpected:
        raise ValueError("Out-of-scope CI jobs not skipped: " + ", ".join(unexpected))
    coverage_note = ""
    if selection["has_coverage"]:
        expected.add("merge-coverage")
        aggregation = needs.get("merge-coverage", {})
        if aggregation.get("result") == "success":
            outputs = aggregation.get("outputs", {})
            mode_output = "authoritative" if selection["full"] else "pr_ready"
            if (not selection["full"] and outputs.get("authoritative") != "false"
                    or selection["full"] and outputs.get("pr_ready") not in (None, "", "false")):
                raise ValueError("Coverage qualified for the wrong CI scope")
            qualified = outputs.get(mode_output)
            if qualified not in ("true", "false"):
                raise ValueError("Successful coverage aggregation has no qualification decision")
            if qualified == "true":
                expected.add("sonar")
            else:
                if needs.get("sonar", {}).get("result") != "skipped":
                    raise ValueError("Diagnostic coverage must not qualify Sonar analysis")
                coverage_note = (" Coverage was merged for diagnosis only; test execution is "
                                 "not qualified and Sonar was not evaluated.")
    if event == "push" and ref == "refs/heads/master":
        expected.update(HOSTED_E2E_JOBS)
    failed = sorted(
        name for name in expected if needs.get(name, {}).get("result") != "success"
    )
    # Unexpected failures are never ignored merely because a plan omitted them.
    failed += sorted(
        name for name, job in needs.items()
        if name not in expected and job.get("result") in ("failure", "cancelled")
    )
    if failed:
        raise ValueError("CI jobs did not succeed: " + ", ".join(failed) + coverage_note)
    if coverage_note:
        raise ValueError("Coverage is not authoritative despite successful selected jobs." + coverage_note)
    if event == "pull_request":
        if needs.get("sonar", {}).get("outputs", {}).get("scan_outcome") != "success":
            raise ValueError("Sonar PR quality gate was not evaluated successfully; see the SonarCloud job.")
        prefix = ("Complete declared CI checks passed." if selection["full"] else
                  "Selected service checks passed. Full Rust monorepo coverage was NOT evaluated; "
                  "Web coverage was admitted.")
        return f"{prefix} Sonar PR quality gate passed."
    return "Complete declared CI checks passed. Full coverage was submitted to Sonar."


def verify_base_clippy_directory(directory, base_sha, root=ROOT):
    """Admit a restored master Clippy directory only when toolchain, policy and SHA match."""
    if not SHA.fullmatch(base_sha or ""):
        raise ValueError("Invalid PR base SHA")
    directory = Path(directory)
    receipt = json.loads((directory / "clippy-receipt.json").read_text(encoding="utf-8"))
    combined = complete_clippy_report(directory)
    if (receipt.get("schema") != "aiforall.ci-clippy/v1"
            or receipt.get("identity", {}).get("GITHUB_SHA") != base_sha
            or receipt.get("report_sha256") != hashlib.sha256(combined).hexdigest()
            or receipt.get("policy_sha256") != hashlib.sha256((Path(root) / ".cargo/config.toml").read_bytes()).hexdigest()
            or receipt.get("toolchain_sha256") != hashlib.sha256((Path(root) / "rust-toolchain.toml").read_bytes()).hexdigest()
            or receipt.get("package_args") != ["--workspace"]):
        raise ValueError("Base Clippy report does not match current toolchain, policy or base SHA")
    return receipt


class _SafeArtifactRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, url):
        parsed = urllib.parse.urlsplit(url)
        if not (parsed.scheme == "https" and parsed.hostname and (
            parsed.hostname == "api.github.com"
            or parsed.hostname.endswith(".githubusercontent.com")
            or parsed.hostname.endswith(".blob.core.windows.net")
        )):
            raise ValueError("Disallowed Clippy artifact redirect host")
        redirected = super().redirect_request(request, fp, code, message, headers, url)
        if redirected is not None and parsed.hostname != "api.github.com":
            redirected.remove_header("Authorization")
            redirected.remove_header("Cookie")
        return redirected


def acquire_base_clippy(base_sha, destination, *, environment=os.environ, root=ROOT, opener=None):
    """Reuse an immutable master push Clippy artifact when available and policy-identical."""
    if not SHA.fullmatch(base_sha or ""):
        raise ValueError("Invalid PR base SHA")
    repo = environment.get("GITHUB_REPOSITORY", "")
    token = environment.get("GH_TOKEN", "")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo) or not token:
        raise ValueError("Missing repository or token for base Clippy lookup")
    client = urllib.request.build_opener(_SafeArtifactRedirect()) if opener is None else opener
    headers = {
        "Authorization": f"Bearer {token}",
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "aiforall-ci-clippy-base",
    }

    def api_json(suffix):
        req = urllib.request.Request(f"https://api.github.com/repos/{repo}/{suffix}", headers=headers)
        with client.open(req, timeout=30) as resp:
            raw = resp.read(4 * 1024 ** 2 + 1)
        if len(raw) > 4 * 1024 ** 2:
            raise ValueError("Oversized GitHub API response")
        return json.loads(raw.decode("utf-8"))

    runs = api_json(
        f"actions/workflows/ci.yml/runs?event=push&branch=master&head_sha={base_sha}&per_page=10"
    ).get("workflow_runs", [])
    eligible = sorted(
        (r for r in runs if r.get("head_sha") == base_sha and r.get("event") == "push"
         and r.get("head_branch") == "master" and r.get("path") == ".github/workflows/ci.yml"
         and type(r.get("id")) is int and type(r.get("run_attempt")) is int),
        key=lambda r: (r["id"], r["run_attempt"]),
        reverse=True,
    )
    for run in eligible:
        run_id, attempt = run["id"], run["run_attempt"]
        artifact_name = f"clippy-a{attempt}"
        artifacts = api_json(f"actions/runs/{run_id}/artifacts?per_page=100").get("artifacts", [])
        matches = [
            a for a in artifacts
            if a.get("name") == artifact_name and a.get("expired") is False
            and type(a.get("id")) is int and isinstance(a.get("digest"), str)
            and re.fullmatch(r"sha256:[a-f0-9]{64}", a["digest"])
            and 0 < int(a.get("size_in_bytes", 0)) <= MAX_CLIPPY_ZIP
            and a.get("workflow_run", {}).get("head_sha") == base_sha
        ]
        if len(matches) != 1:
            continue
        item = matches[0]
        req = urllib.request.Request(
            f"https://api.github.com/repos/{repo}/actions/artifacts/{item['id']}/zip",
            headers=headers,
        )
        buf = io.BytesIO()
        digest = hashlib.sha256()
        with client.open(req, timeout=60) as resp:
            while chunk := resp.read(1024 * 1024):
                if buf.tell() + len(chunk) > MAX_CLIPPY_ZIP:
                    raise ValueError("Clippy artifact zip exceeds limit")
                digest.update(chunk)
                buf.write(chunk)
        if "sha256:" + digest.hexdigest() != item["digest"]:
            raise ValueError("Clippy artifact API digest mismatch")
        buf.seek(0)
        staging = Path(destination)
        if staging.exists():
            for child in staging.iterdir():
                if child.is_file() and not child.is_symlink():
                    child.unlink()
        else:
            staging.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(buf) as archive:
            infos = archive.infolist()
            names = {info.filename for info in infos}
            if len(infos) != len(CLIPPY_FILES) or names != CLIPPY_FILES:
                raise ValueError("Unexpected Clippy artifact archive members")
            for info in infos:
                if (stat.S_IFMT(info.external_attr >> 16) not in (0, stat.S_IFREG)
                        or info.flag_bits & 1 or info.file_size > MAX_CLIPPY_ZIP):
                    raise ValueError("Invalid Clippy archive entry")
                (staging / info.filename).write_bytes(archive.read(info))
        verify_base_clippy_directory(staging, base_sha, root=root)
        return run_id, attempt
    raise ValueError("No verified master Clippy artifact available for base SHA")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "command",
        choices=("clippy-packages", "clippy-create", "clippy-verify", "clippy-acquire-base", "status"),
    )
    parser.add_argument("--directory", type=Path)
    parser.add_argument("--producer-attempt")
    parser.add_argument("--base")
    args = parser.parse_args()
    if args.command == "clippy-packages":
        print("\n".join(clippy_packages(parse_execution_scope(os.environ["CI_EXECUTION_SCOPE"]))))
        return 0
    if args.command == "clippy-acquire-base":
        try:
            run_id, attempt = acquire_base_clippy(args.base, args.directory)
        except Exception as error:
            print(f"Base Clippy artifact unavailable ({error}); falling back to local base compilation.")
            return 1
        print(f"Reused verified master Clippy artifact from run {run_id} attempt {attempt} for {args.base}.")
        return 0
    if args.command == "status":
        message = status(json.loads(os.environ["CI_NEEDS"]),
                         event=os.environ["CI_EVENT"], ref=os.environ["CI_REF"])
        print(message)
        if os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
                stream.write(message + "\n")
        return 0
    if args.producer_attempt is not None and args.command != "clippy-verify":
        parser.error("--producer-attempt is only for verifying retained Clippy evidence")
    value = clippy_evidence(args.directory, producer_attempt=args.producer_attempt)
    receipt = args.directory / "clippy-receipt.json"
    if args.command == "clippy-create":
        if receipt.exists():
            raise ValueError("Refusing stale Clippy receipt")
        receipt.write_text(json.dumps(value, sort_keys=True), encoding="utf-8")
    elif json.loads(receipt.read_text(encoding="utf-8")) != value:
        raise ValueError("Foreign, stale or corrupted Clippy report")
    return 0


if __name__ == "__main__":
    sys.exit(main())
