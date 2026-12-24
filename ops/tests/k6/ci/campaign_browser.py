"""Pinned Docker launcher for the two browser cases on disposable hosted E2E only.

The parent owns provisioning, TLS trust, named-check reception and all deltas.
This helper executes the selected browser scenario, not a replacement probe.
"""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
from typing import NamedTuple

from binaries import ROOT, Refused, require, sha, strict_json
import browser as browser_profile
import browser_container as trial
from runtime import hosted, write_json
from safety import Child, Rejected, CODES, BROWSER_DIAGNOSTICS, child_environment, new_output, private_path

HERE = Path(__file__).resolve().parent
OWNER = "k6-ci-oauth-browser"
OAUTH = "auth-oauth-browser"
WORK = "work-connect-browser"
LDAP = "auth-work-ldap"
AD = "auth-work-ad-contract"
DIRECTORY_FILES = {LDAP: "work-ldap-fixture.json", AD: "work-ad-fixture.json"}
DIRECTORY_TIMEOUTS = {LDAP: 540, AD: 540}


class BrowserCase(NamedTuple):
    state_key: str
    prefix: str
    owner: str
    label: str
    script: str
    qualification: str
    origin: str
    target: str


CASES = {
    OAUTH: BrowserCase("browser_container", "browser", OWNER, "aiforall.dev/oauth-browser-",
                       "scenarios/auth/oauth-browser.js", "OAUTH_BROWSER_EXECUTION", "https://127.0.0.1:18443", "target.json"),
    WORK: BrowserCase("work_connect_browser", "work-connect-browser", "k6-ci-work-connect-browser",
                      "aiforall.dev/work-connect-browser-", "scenarios/pilots/work-connect.js", "WORK_CONNECT_BROWSER_EXECUTION",
                      "https://127.0.0.1:18446", "work-connect-target.json"),
    LDAP: BrowserCase("ldap_browser", "ldap-browser", "k6-ci-ldap-browser",
                      "aiforall.dev/ldap-browser-", "scenarios/auth/work-ldap.js", "LDAP_BROWSER_EXECUTION",
                      "https://127.0.0.1:18443", "target.json"),
    AD: BrowserCase("ad_browser", "ad-contract-browser", "k6-ci-ad-contract-browser",
                    "aiforall.dev/ad-contract-browser-", "scenarios/auth/work-ldap.js", "AD_CONTRACT_BROWSER_EXECUTION",
                    "https://127.0.0.1:18443", "target.json"),
}
ADDITIONAL_FILES = ("ci/campaign_browser.py", "ci/runtime.py", "ci/artifacts.py", CASES[OAUTH].script, CASES[WORK].script,
                      "lib/summary.js", "lib/campaign-target.js", "lib/case-contract.js", "lib/browser-oauth.js",
                    "lib/browser-key.js", "scenarios/catalog.json", CASES[LDAP].script,
                    "lib/browser-session.js", "lib/totp.js", "lib/directory-phase.js", "lib/managed-directory.js",
                    "lib/work-ad.js")
RESULT_FIELDS = {"qualification", "run_id", "exit", "cleanup", "sandbox", "renderer_observed",
                 "witnesses", "diagnostic", "process_security", "startup"}
STARTUP_CAUSES = {"NO_USABLE_SANDBOX", "NAMESPACE_DENIED", "SUID_HELPER", "CRASHPAD", "LIBRARY_LOAD",
                  "RESOURCE_EXHAUSTION", "PROFILE_LOCK", "FILESYSTEM_SANDBOX_FAILURE", "DISPLAY_SERVER_MISSING",
                  "GRAPHICS_INIT_FAILURE", "UNIX_SOCKET_PATH_TOO_LONG"}
CONTAINER_OUTPUT = "/run/case"
WITNESS_FIELDS = {"pid", "uid", "start_ticks", "seccomp_mode", "filters", "additional_filter",
                  "user_namespace_isolated", "pid_namespace_isolated", "no_new_privileges", "forbidden_flags_absent"}


def browser_case(case):
    require(isinstance(case, str) and case in CASES, "E2E_BROWSER_CASE")
    return CASES[case]


def receipt_path(runtime, spec):
    return runtime.directory / "private" / (spec.prefix + "-docker-resources.jsonl")


def record(runtime, event, identity, safe, *, case=OAUTH):
    spec = browser_case(case)
    require(re.fullmatch(r"[a-f0-9]{64}", identity), "E2E_BROWSER_CONTAINER_ID")
    row = dict(timestamp=datetime.now(timezone.utc).isoformat(), event=event, kind="container", id=identity,
               safe_to_delete=safe, owner=spec.owner, run_id=runtime.state["job_run_id"],
               run_attempt=runtime.state["job_attempt"], campaign=runtime.state["run_id"])
    registry = ROOT / ".tmp" / ("docker-resources-" + datetime.now(timezone.utc).strftime("%Y%m%d") + ".log")
    # Attempt both writes even if one sink fails; never treat a partial write as success.
    failure = None
    for path in (registry, receipt_path(runtime, spec)):
        try:
            if path == registry:
                registry.parent.mkdir(exist_ok=True)
            require(not path.is_symlink(), "E2E_BROWSER_RECEIPTS")
            with path.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps(row, sort_keys=True) + "\n")
                stream.flush()
                os.fsync(stream.fileno())
        except (OSError, Refused) as error:
            failure = error
    if failure is not None:
        raise failure


def prepare(runtime, browser_directory):
    hosted()
    require(all(spec.state_key not in runtime.state for spec in CASES.values()), "E2E_BROWSER_REPLAY")
    security = strict_json(runtime.docker(["info", "--format", "{{json .SecurityOptions}}"]))
    require("name=apparmor" in security and "name=seccomp,profile=builtin" in security, "E2E_BROWSER_DAEMON_SECURITY")
    package = new_output(str(runtime.directory / "private/browser-package"))
    context = trial.prepare_context(package, browser_directory)
    integrated = runtime.state.get("shard") == "enterprise-ad"
    extra = ("ci/config/samba-browser.json", "ci/config/samba-krb5.conf") if integrated else ()
    for name in (*ADDITIONAL_FILES, *extra):
        target = context / "ops/tests/k6" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(HERE.parent / name, target)
    profile, _derived, facts = trial.acquire_seccomp(package)
    base = strict_json((HERE / "images.lock.json").read_bytes())["runtime"]
    require(re.fullmatch(r"ubuntu:24\.04@sha256:[a-f0-9]{64}", base), "E2E_BROWSER_RUNTIME_PIN")
    before = sorted(runtime.container_ids())
    runtime.state["browser_container"] = dict(profile=str(profile), profile_sha256=sha(profile),
        profile_facts=facts, uid=os.getuid(), gid=os.getgid(), before=before, cleanup="NOT_RUN")
    runtime.save()
    iid = package / "private/image.iid"
    try:
        runtime.docker(["build", "--platform", "linux/amd64", "--iidfile", str(iid), "--build-arg", "RUNTIME_IMAGE=" + base,
                        "--build-arg", f"INTEGRATED_SIGN_IN={int(integrated)}",
                        "--file", str(context / "Dockerfile"), str(context)], timeout=900)
    finally:
        runtime.observe_images()
    identity = iid.read_text().strip()
    require(re.fullmatch(r"sha256:[a-f0-9]{64}", identity), "E2E_BROWSER_IMAGE_ID")
    runtime.state["browser_container"].update(image_id=identity, base=base)
    runtime.save()


def case_labels(runtime, spec):
    return {spec.label + "campaign": runtime.state["run_id"], spec.label + "run": runtime.state["job_run_id"],
            spec.label + "attempt": runtime.state["job_attempt"]}


def create_arguments(runtime, output, inputs, *, case=OAUTH):
    spec = browser_case(case)
    state = runtime.state["browser_container"]
    profile = Path(state["profile"])
    require(profile.is_file() and not profile.is_symlink() and sha(profile) == state["profile_sha256"], "E2E_BROWSER_PROFILE_CHANGED")
    require(state["uid"] != 0 and re.fullmatch(r"sha256:[a-f0-9]{64}", state["image_id"]), "E2E_BROWSER_IMAGE_ID")
    require(all(path.is_absolute() and "," not in str(path) for path in (output, inputs)), "E2E_BROWSER_MOUNT_PATH")
    args = ["create", "--read-only", "--network", "host", "--cap-drop", "ALL",
        "--security-opt", "no-new-privileges", "--security-opt", "seccomp=" + str(profile),
        "--user", f"{state['uid']}:{state['gid']}", "--pids-limit", "512", "--memory", "1536m",
        "--cpus", "2", "--shm-size", "256m", "--tmpfs", "/tmp:rw,nosuid,noexec,size=64m",
        "--mount", "type=bind,src=" + str(output) + ",dst=" + CONTAINER_OUTPUT,
        "--mount", "type=bind,src=" + str(inputs) + ",dst=/run/campaign-input,readonly"]
    for key, value in case_labels(runtime, spec).items():
        args += ["--label", key + "=" + value]
    if case in DIRECTORY_FILES:
        args += ["--add-host", "work-orion.aiforall-local-full.svc.cluster.local:127.0.0.1"]
        args += ["--add-host", "work-dex.aiforall-local-full.svc.cluster.local:127.0.0.1"]
    args += ["--entrypoint", "python3"]
    for key in ("GITHUB_ACTIONS", "GITHUB_JOB", "GITHUB_REF", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"):
        args += ["--env", key + "=" + os.environ[key]]
    for key in ("GITHUB_EVENT_NAME", "GITHUB_REPOSITORY", "GITHUB_WORKFLOW_REF",
                "RUNNER_ENVIRONMENT", "K6_PR_MODE", "GITHUB_BASE_REF"):
        if key in os.environ:
            args += ["--env", key + "=" + os.environ[key]]
    return [*args, state["image_id"], "-B", "/opt/AIForAll/ops/tests/k6/ci/campaign_browser.py", "run",
            "--output", CONTAINER_OUTPUT, "--run-id", runtime.state["run_id"], *(["--case", case] if case != OAUTH else [])]


def accept_result(raw, run_id, uid, *, case=OAUTH):
    spec = browser_case(case)
    value = strict_json(raw)
    require(isinstance(value, dict) and value.keys() == RESULT_FIELDS
            and value["qualification"] == spec.qualification and value["run_id"] == run_id, "E2E_BROWSER_RESULT_SCHEMA")
    require(value["exit"] is None or type(value["exit"]) is int and -255 <= value["exit"] <= 255, "E2E_BROWSER_RESULT_EXIT")
    require(all(type(value[key]) is bool for key in ("cleanup", "sandbox", "renderer_observed"))
            and value["diagnostic"] in (None, *CODES, "BROWSER_EXECUTION_FAILED"), "E2E_BROWSER_RESULT_FIELDS")
    startup = value["startup"]
    require(isinstance(startup, dict) and startup.keys() == {"browser", "causes"}
            and startup["browser"] in (None, *BROWSER_DIAGNOSTICS)
            and isinstance(startup["causes"], list) and len(startup["causes"]) <= len(STARTUP_CAUSES)
            and all(isinstance(cause, str) and cause in STARTUP_CAUSES for cause in startup["causes"]), "E2E_BROWSER_STARTUP_SCHEMA")
    require(isinstance(value["witnesses"], list) and len(value["witnesses"]) <= 4, "E2E_BROWSER_WITNESS_SCHEMA")
    identities = set()
    for witness in value["witnesses"]:
        require(isinstance(witness, dict) and witness.keys() == WITNESS_FIELDS
                and all(type(witness[key]) is int and 0 < witness[key] < 2**63 for key in ("pid", "uid", "start_ticks", "filters"))
                and witness["uid"] == uid and type(witness["seccomp_mode"]) is int and witness["seccomp_mode"] == 2
                and all(witness[key] is True for key in WITNESS_FIELDS - {"pid", "uid", "start_ticks", "filters", "seccomp_mode"}),
                "E2E_BROWSER_WITNESS_SCHEMA")
        identity = (witness["pid"], witness["uid"], witness["start_ticks"])
        require(identity not in identities, "E2E_BROWSER_DUPLICATE_WITNESS")
        identities.add(identity)
    security = value["process_security"]
    require(isinstance(security, dict) and security.keys() == {"apparmor", "seccomp_mode", "filters", "no_new_privileges"}
            and security["apparmor"] == "DOCKER_DEFAULT" and type(security["seccomp_mode"]) is int and security["seccomp_mode"] == 2
            and type(security["filters"]) is int and security["filters"] >= 1
            and type(security["no_new_privileges"]) is int and security["no_new_privileges"] == 1, "E2E_BROWSER_PROCESS_SECURITY")
    require(all(w["filters"] > security["filters"] for w in value["witnesses"]), "E2E_BROWSER_FILTER_EVIDENCE")
    require(not value["sandbox"] or value["renderer_observed"] and bool(value["witnesses"]), "E2E_BROWSER_WITNESS_REQUIRED")
    return value


def validate_mounts(mounts, output, inputs):
    # Docker may expose --tmpfs in Mounts as well as in HostConfig.Tmpfs.
    binds = [mount for mount in mounts if mount.get("Type") == "bind"]
    temporary = [mount for mount in mounts if mount.get("Type") == "tmpfs"]
    require(len(binds) == 2 and len(temporary) <= 1 and len(mounts) == len(binds) + len(temporary)
            and all(mount.get("Destination") == "/tmp" and mount.get("Source", "") == "" and mount.get("RW") is True for mount in temporary)
            and {(m["Source"], m["Destination"], m["RW"]) for m in binds}
                == {(str(output), CONTAINER_OUTPUT, True), (str(inputs), "/run/campaign-input", False)}, "E2E_BROWSER_MOUNTS")


def check_identity(runtime, spec, value, identity):
    labels = value["Config"].get("Labels", {})
    expected = case_labels(runtime, spec)
    prefixes = tuple(item.label for item in CASES.values())
    require(value["Id"] == identity and value["Image"] == runtime.state[spec.state_key]["image_id"]
            and isinstance(labels, dict) and {k: v for k, v in labels.items() if k.startswith(prefixes)} == expected,
            "E2E_BROWSER_IDENTITY")


def execute(runtime, output, case=OAUTH):
    spec = browser_case(case)
    hosted()
    prepared = runtime.state["browser_container"]
    private = runtime.directory / "private"
    inputs = private / (spec.prefix + "-input")
    path = output / "private" / (spec.prefix + "-result.json")
    require(output == private / "cases" / case and output.resolve() == output and path.parent.is_dir()
            and not path.parent.is_symlink() and not path.exists() and not path.is_symlink(), "E2E_BROWSER_OUTPUT")
    require(not inputs.exists() and not inputs.is_symlink() and not receipt_path(runtime, spec).exists()
            and not receipt_path(runtime, spec).is_symlink(), "E2E_BROWSER_INPUT_REPLAY")
    if case != OAUTH:
        require(spec.state_key not in runtime.state, "E2E_BROWSER_REPLAY")
        # Share only the immutable image/profile evidence, never the OAuth attempt.
        before = sorted(set(prepared["before"]) | runtime.container_ids())
        runtime.state[spec.state_key] = dict(image_id=prepared["image_id"], uid=prepared["uid"], gid=prepared["gid"],
                                             profile_facts=prepared.get("profile_facts"), base=prepared.get("base"), before=before)
    state = runtime.state[spec.state_key]
    require(not any(key in state for key in ("attempted", "container_id", "result")), "E2E_BROWSER_REPLAY")
    state.update(attempted=True, cleanup="NOT_RUN")
    try:
        runtime.save()
        inputs.mkdir(mode=0o700)
        sources = ["options.json", spec.target, "pki/ca-bundle.crt"]
        if case == WORK:
            sources.append("work-connect-fixture.json")
        elif case in DIRECTORY_FILES:
            sources.append(DIRECTORY_FILES[case])
        for source in sources:
            origin = private / source
            require(origin.is_file() and origin.resolve() == origin, "E2E_BROWSER_INPUT")
            target = inputs / origin.name
            shutil.copyfile(origin, target)
            target.chmod(0o400)
        args = create_arguments(runtime, output, inputs, case=case)
        identity = runtime.docker(args).decode().strip()
        require(re.fullmatch(r"[a-f0-9]{64}", identity) and identity not in state["before"]
                and all(runtime.state.get(item.state_key, {}).get("container_id") != identity for item in CASES.values()),
                "E2E_BROWSER_CONTAINER_ID")
        state["container_id"] = identity
        record(runtime, "created", identity, "no", case=case)
        runtime.save()
        inspected = runtime.inspect(identity)
        check_identity(runtime, spec, inspected, identity)
        expected = strict_json(Path(prepared["profile"]).read_bytes())
        state["policy"] = trial.container_policy(inspected, state["uid"], state["gid"], applied=False,
                                                  expected_seccomp=expected, expected_network="host")
        validate_mounts(inspected.get("Mounts", []), output, inputs)
        runtime.save()
        runtime.docker(["start", identity])
        status = runtime.docker(["wait", identity], timeout=DIRECTORY_TIMEOUTS.get(case, 140) + 20).decode().strip()
        require(re.fullmatch(r"[0-9]{1,3}", status), "E2E_BROWSER_CONTAINER_EXIT")
        require(path.is_file() and not path.parent.is_symlink() and not path.is_symlink()
                and path.stat().st_size <= 65536, "E2E_BROWSER_RESULT_MISSING")
        result = accept_result(path.read_bytes(), runtime.state["run_id"], state["uid"], case=case)
        state["result"] = result
        state["container_exit"] = int(status)
        runtime.save()
        require(int(status) == 0 and result["exit"] == 0 and result["diagnostic"] is None
                and result["cleanup"] and result["sandbox"] and result["renderer_observed"], "E2E_BROWSER_CONTAINER_FAILED")
        return result
    finally:
        clean(runtime)


def browser_receipts(runtime, *, case=None):
    rows = []
    events = {"created": "no", "stopped": "no", "reclassified": "yes", "removed": "yes"}
    for spec in (CASES.values() if case is None else (browser_case(case),)):
        path = receipt_path(runtime, spec)
        require(not path.is_symlink(), "E2E_BROWSER_RECEIPTS")
        if not path.exists():
            continue
        require(path.is_file() and path.stat().st_size <= 65536, "E2E_BROWSER_RECEIPTS")
        fixed = dict(kind="container", owner=spec.owner, campaign=runtime.state["run_id"],
                     run_id=runtime.state["job_run_id"], run_attempt=runtime.state["job_attempt"])
        require(re.fullmatch(r"[a-f0-9]{32}", fixed["campaign"]) and re.fullmatch(r"[0-9]+", fixed["run_id"])
                and re.fullmatch(r"[0-9]+", fixed["run_attempt"]), "E2E_BROWSER_RECEIPTS")
        for line in path.read_bytes().splitlines():
            if not line.strip():
                continue
            row = strict_json(line)
            require(isinstance(row, dict) and row.keys() == fixed.keys() | {"timestamp", "event", "id", "safe_to_delete"}
                    and all(row[k] == v for k, v in fixed.items())
                    and isinstance(row["event"], str) and row["event"] in events and row["safe_to_delete"] == events[row["event"]]
                    and isinstance(row["id"], str) and re.fullmatch(r"[a-f0-9]{64}", row["id"])
                    and isinstance(row["timestamp"], str)
                    and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{6})?\+00:00", row["timestamp"]),
                    "E2E_BROWSER_RECEIPTS")
            rows.append(row)
    return rows


def clean(runtime):
    if not any(spec.state_key in runtime.state for spec in CASES.values()):
        return
    hosted()
    require(runtime.state["host"] == socket.gethostname()
            and runtime.state["boot_id"] == Path("/proc/sys/kernel/random/boot_id").read_text().strip(), "E2E_BROWSER_FOREIGN_HOST")
    failure = None
    for case, spec in CASES.items():
        if spec.state_key not in runtime.state:
            continue
        try:
            clean_case(runtime, case, spec)
        except Exception as error:
            # A disputed receipt cannot authorize deletion or strand the other case.
            runtime.state[spec.state_key]["cleanup"] = "FAIL"
            failure = error
    if failure is not None:
        raise failure


def clean_case(runtime, case, spec):
    state = runtime.state[spec.state_key]
    rows = browser_receipts(runtime, case=case)
    created = [row["id"] for row in rows if row.get("event") == "created"]
    require(len(created) <= 1 and all(row["id"] in created for row in rows), "E2E_BROWSER_RECEIPT_CONFLICT")
    identity = state.get("container_id")
    if identity is None and created:
        identity = created[0]
        state["container_id"] = identity
    if identity:
        require(created == [identity] and identity not in state["before"]
                and all(runtime.state.get(other.state_key, {}).get("container_id") != identity
                        for other in CASES.values() if other != spec), "E2E_BROWSER_OWNERSHIP")
        for registry in sorted((ROOT / ".tmp").glob("docker-resources-*.log")):
            require(not registry.is_symlink() and registry.stat().st_size <= 4 * 1024**2, "E2E_BROWSER_REGISTRY_LIMIT")
            rows += [strict_json(line) for line in registry.read_bytes().splitlines() if line.strip()]
        for row in rows:
            if row.get("kind") == "container" and row.get("id") == identity:
                require(row.get("owner") == spec.owner and row.get("run_id") == runtime.state["job_run_id"]
                        and row.get("run_attempt") == runtime.state["job_attempt"] and row.get("campaign") == runtime.state["run_id"]
                        and row.get("safe_to_delete") in ("yes", "no"), "E2E_BROWSER_RECEIPT_CONFLICT")
        if identity in runtime.container_ids():
            value = runtime.inspect(identity)
            check_identity(runtime, spec, value, identity)
            if value["State"]["Running"]:
                runtime.docker(["stop", "--time", "20", identity], timeout=30)
            require(runtime.inspect(identity)["State"]["Running"] is False, "E2E_BROWSER_STOP_UNPROVEN")
            record(runtime, "stopped", identity, "no", case=case)
            record(runtime, "reclassified", identity, "yes", case=case)
            runtime.docker(["rm", identity])
            record(runtime, "removed", identity, "yes", case=case)
        require(identity not in runtime.container_ids(), "E2E_BROWSER_CLEANUP_INCOMPLETE")
    remaining = runtime.docker(["container", "ls", "--all", "--no-trunc", "--format", "{{.ID}}", "--filter",
        "label=" + spec.label + "campaign=" + runtime.state["run_id"]]).strip()
    require(not remaining, "E2E_BROWSER_UNRECEIPTED_CONTAINER")
    state["cleanup"] = "PASS"
    runtime.save()


def domain_sign_in(env, inputs, run_id):
    """Establish a fresh non-forwardable domain session before Chromium starts."""
    data = strict_json((inputs / DIRECTORY_FILES[AD]).read_bytes())
    require(data["run_id"] == run_id and re.fullmatch(r"[\w-]{43}", data["directory_password"], re.ASCII),
            "E2E_AD_BROWSER_INPUT")
    cache = Path("/tmp/oodhive-domain")
    require(not cache.exists() and not cache.is_symlink(), "E2E_AD_BROWSER_CACHE")
    env.update(KRB5_CONFIG=str(HERE / "config/samba-krb5.conf"), KRB5CCNAME="FILE:" + str(cache))
    result = subprocess.run(["/usr/bin/kinit", "-F", "-l", "15m", "alex@EXAMPLE.ORG"],
                            input=(data["directory_password"] + "\n").encode("ascii"),
                            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=12)
    require(result.returncode == 0 and cache.is_file() and cache.stat().st_uid == os.getuid()
            and cache.stat().st_mode & 0o077 == 0, "E2E_AD_DOMAIN_SIGN_IN")
    # Resolve the one service principal while the client can reach the TCP
    # forward. The provider still requires a fresh browser Negotiate exchange.
    service = "HTTP/work-dex.aiforall-local-full.svc.cluster.local@EXAMPLE.ORG"
    ticket = subprocess.run(["/usr/bin/kvno", "-q", service], env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
    require(ticket.returncode == 0, "E2E_AD_SERVICE_TICKET")


def end_domain_sign_in(runtime):
    """Withdraw only this browser's disposable Kerberos cache, between fresh contexts."""
    hosted()
    spec = browser_case(AD)
    state = runtime.state[spec.state_key]
    identity = state["container_id"]
    require(runtime.state["shard"] == "enterprise-ad" and re.fullmatch(r"[a-f0-9]{64}", identity)
            and identity not in state["before"], "E2E_AD_BROWSER_OWNER")
    check_identity(runtime, spec, runtime.inspect(identity), identity)
    runtime.docker(["exec", identity, "/usr/bin/kdestroy", "-c", "FILE:/tmp/oodhive-domain"], timeout=8)
    runtime.docker(["exec", identity, "/usr/bin/test", "!", "-e", "/tmp/oodhive-domain"], timeout=8)


def in_container(output, run_id, *, case=OAUTH):
    spec = browser_case(case)
    hosted()
    require(Path("/.dockerenv").is_file() and re.fullmatch(r"[a-f0-9]{32}", run_id), "E2E_BROWSER_CONTAINER_REQUIRED")
    os.umask(0o077)
    output = Path(output)
    private_path(output, directory=True)
    inputs = Path("/run/campaign-input")
    pins = browser_profile.tools(Path("/opt/browser"))
    child = Child()
    security = trial.process_security(Path("/proc/self/attr/current").read_text(), Path("/proc/self/status").read_text())
    result = dict(qualification=spec.qualification, run_id=run_id, diagnostic=None, process_security=security)
    result["startup"] = dict(browser=None, causes=[])
    env = child_environment(output)
    env.update(K6_RUN_ID=run_id, K6_ORIGIN=spec.origin, K6_CAMPAIGN_FILE=str(inputs / spec.target),
        K6_SUMMARY_PATH=str(output / "private/summary.json"), SSL_CERT_FILE=str(inputs / "ca-bundle.crt"),
        K6_BROWSER_EXECUTABLE_PATH=pins["chromium"]["path"], K6_EXPECTED_BROWSER_VERSION=pins["chromium"]["version"],
        K6_BROWSER_ARGS="enable-logging,log-level=2,log-file=" + str(output / "private/chromium.log"))
    if case == WORK:
        env.update(K6_CASE_ID=WORK, WORK_CONNECT_FIXTURE_FILE=str(inputs / "work-connect-fixture.json"))
    elif case in DIRECTORY_FILES:
        env.update(K6_CASE_ID=case, K6_BROWSER_FIXTURE_FILE=str(inputs / DIRECTORY_FILES[case]))
    try:
        require(security["apparmor"] == "DOCKER_DEFAULT" and security["seccomp_mode"] == 2
                and security["no_new_privileges"] == 1 and type(security["filters"]) is int and security["filters"] >= 1,
                "E2E_BROWSER_PROCESS_SECURITY")
        if case == AD:
            domain_sign_in(env, inputs, run_id)
        code = child.execute([pins["k6"]["path"], "run", "--quiet", "--no-usage-report", "--address", "127.0.0.1:0",
                              "--config", str(inputs / "options.json"), str(HERE.parent / spec.script)],
                             output=output, env=env, timeout=DIRECTORY_TIMEOUTS.get(case, 140), browser=True)
        require(code == 0 and child.cleanup and child.sandbox and child.renderer_observed, "E2E_BROWSER_CHILD_EVIDENCE")
    except Rejected as error:
        result["diagnostic"] = error.code
        result["startup"]["browser"] = getattr(error, "browser_diagnostic", None)
    except Exception:
        result["diagnostic"] = "BROWSER_EXECUTION_FAILED"
    finally:
        result["startup"]["causes"] = sorted(set(browser_profile.native_diagnostic(child.stderr)["causes"]
            + browser_profile.private_log_diagnostic(output / "private/chromium.log")["causes"]))
        result.update(exit=child.code, cleanup=child.cleanup, sandbox=child.sandbox,
                      renderer_observed=child.renderer_observed, witnesses=child.sandbox_proof)
        write_json(output / "private" / (spec.prefix + "-result.json"), result)
    return 0 if result["diagnostic"] is None else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("run",))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--case", choices=tuple(CASES), default=OAUTH)
    args = parser.parse_args()
    try:
        sys.exit(in_container(args.output, args.run_id, case=args.case))
    except Exception:
        print("Browser execution incomplete; no raw diagnostics exported")
        sys.exit(1)
