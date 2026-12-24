"""Portable producer/consumer refusal tests; no Docker or compilation."""
import copy
from datetime import datetime, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import binaries as b
import artifacts as a
import package as p

SHA, SDK = "a" * 40, "b" * 40
ELF = {"architecture": "x86_64", "interpreter": "/lib64/ld-linux-x86-64.so.2",
       "needed": ["libc.so.6"], "required_versions": ["GLIBC_2.39"]}


def executable(marker=b""):
    header = bytearray(64)
    header[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<H", header, 16, 3)
    struct.pack_into("<H", header, 18, 62)
    return bytes(header) + marker


def inspect(args):
    if "--program-headers" in args:
        return "[Requesting program interpreter: /lib64/ld-linux-x86-64.so.2]"
    if "--dynamic" in args:
        return "(NEEDED) Shared library: [libc.so.6]"
    return "Name: GLIBC_2.39"


def manifest(data=None):
    data = executable() if data is None else data
    return dict(schema=b.SCHEMA, role="oauth", repository="owner/repo", repository_id=123,
                workflow_path=".github/workflows/ci.yml", workflow_id=456, source_sha=SHA, sdk_sha=SDK,
                run_id=789, run_attempt=1, job=b.BUILD_JOBS["oauth"], job_name=b.ROLES["oauth"],
                cargo_profile="dev", output_directory="debug", target="x86_64-unknown-linux-gnu",
                producer_os="ubuntu-24.04", libc="glibc 2.39", cargo="cargo 1.99.1", rustc="rustc 1.99.1",
                instrumentation="none", flags={
                    "environment": {name: "sccache" if name == "RUSTC_WRAPPER" else "" for name in b.FLAG_NAMES},
                    "cargo_config_sha256": {}, "compiler_cache": b.compiler_cache_module().expected_attestation()},
                build_args=["build", "--locked", "--package", "oauth-connect-service"],
                cargo_lock_sha256="c" * 64, inventory_sha256="d" * 64,
                files=[dict(package="oauth-connect-service", name="oauth-connect-service", path="bin/oauth-connect-service",
                            size=len(data), sha256=hashlib.sha256(data).hexdigest(), elf=ELF)])


EXPECTED = {"role": "oauth", "repository": "owner/repo", "repository_id": 123,
            "workflow_id": 456, "source_sha": SHA, "sdk_sha": SDK, "run_id": 789, "run_attempt": 1,
            "cargo_lock_sha256": "c" * 64, "inventory_sha256": "d" * 64}
OUTPUTS = {"oauth-connect-service": "oauth-connect-service"}


def bundle(path, value=None, data=None, extra=None):
    data = executable() if data is None else data
    value = manifest(data) if value is None else value
    with tarfile.open(path, "w:gz") as archive:
        for name, raw in (("manifest.json", json.dumps(value).encode()), ("bin/oauth-connect-service", data)):
            member = tarfile.TarInfo(name)
            member.size = len(raw)
            archive.addfile(member, io.BytesIO(raw))
        if extra:
            archive.addfile(extra, io.BytesIO(b""))


class BinaryContractTests(unittest.TestCase):
    def test_v2_rejects_legacy_role_swaps_and_unattested_compiler_caches(self):
        for mutate in (
            lambda x: x.update(schema="aiforall.k6-binaries/v1"),
            lambda x: x.update(job="build"),
            lambda x: x.update(job=b.BUILD_JOBS["iam"]),
            lambda x: x["flags"]["environment"].update(RUSTC_WRAPPER=""),
            lambda x: x["flags"]["environment"].update(RUSTC_WRAPPER="/tmp/sccache"),
            lambda x: x["flags"]["compiler_cache"].update(version="0.0.0"),
            lambda x: x["flags"]["compiler_cache"].update(executable_sha256="f" * 64),
        ):
            value = manifest()
            mutate(value)
            with self.assertRaises(b.Refused):
                b.validate_manifest(value, EXPECTED, OUTPUTS)

    def test_v2_admits_production_and_historical_commands_but_no_other_target_flags(self):
        for prefix in (["build", "--locked"], ["build", "--locked", "--all-targets"]):
            value = manifest()
            value["build_args"] = [*prefix, "--package", "oauth-connect-service"]
            with self.subTest(prefix=prefix):
                b.validate_manifest(value, EXPECTED, OUTPUTS)
            for suffix in ([], ["--package"], ["--package", "different-service"],
                           ["--package", "--release"], ["--tests", "oauth-connect-service"],
                           ["--package", "oauth-connect-service", "--release"]):
                changed = {**value, "build_args": [*prefix, *suffix]}
                with self.subTest(prefix=prefix, suffix=suffix), self.assertRaises(b.Refused):
                    b.validate_manifest(changed, EXPECTED, OUTPUTS)
        with self.assertRaises(b.Refused):
            b.build_packages(["build", "--locked", "--all-targets", "--package",
                              "oauth-connect-service"], allow_all_targets=False)

    def test_producer_records_exact_successful_argv_instead_of_synthesizing_all_targets(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            target = root / "target"
            (target / "debug").mkdir(parents=True)
            (target / "debug/oauth-connect-service").write_bytes(executable())
            (root / "Cargo.lock").write_text("lock")
            (root / "ops/deploy/build").mkdir(parents=True)
            (root / "ops/deploy/build/targets.json").write_text("inventory")
            args = ["build", "--locked", "--package", "oauth-connect-service"]
            environment = dict(
                GITHUB_REPOSITORY="owner/repo", GITHUB_REPOSITORY_ID="123", GITHUB_SHA=SHA,
                GITHUB_RUN_ID="789", GITHUB_RUN_ATTEMPT="1", GITHUB_JOB=b.BUILD_JOBS["oauth"],
                CARGO_TARGET_DIR=str(target), K6_CI_WORKFLOW_ID="456",
                K6_BUILD_ARGS_JSON=json.dumps(args))
            with patch.object(b, "inventory", return_value=OUTPUTS), \
                    patch.object(b.platform, "system", return_value="Linux"), \
                    patch.object(b.platform, "machine", return_value="x86_64"), \
                    patch.object(b.platform, "freedesktop_os_release", return_value={
                        "ID": "ubuntu", "VERSION_ID": "24.04"}), \
                    patch.object(b, "command", side_effect=[SHA, SDK, "glibc 2.39", "cargo 1.99.1", "rustc 1.99.1"]), \
                    patch.object(b, "flags", return_value=manifest()["flags"]), \
                    patch.object(b, "elf", return_value=ELF):
                output = root / "bundle"
                b.publish(root, "oauth", output, environment)
            with tarfile.open(output / "bundle.tar.gz", "r:gz") as archive:
                published = json.load(archive.extractfile("manifest.json"))
            self.assertEqual(published["build_args"], args)
            self.assertNotIn("--all-targets", published["build_args"])
            b.validate_manifest(published, {**EXPECTED,
                "cargo_lock_sha256": b.sha(root / "Cargo.lock"),
                "inventory_sha256": b.sha(root / "ops/deploy/build/targets.json")}, OUTPUTS)

    def test_producer_job_is_bound_to_its_role(self):
        env = dict(GITHUB_REPOSITORY="owner/repo", GITHUB_REPOSITORY_ID="123",
                   GITHUB_SHA=SHA, GITHUB_RUN_ID="789", GITHUB_RUN_ATTEMPT="1",
                   GITHUB_JOB=b.BUILD_JOBS["oauth"])
        self.assertEqual(b.identity(env, "oauth")["GITHUB_JOB"], b.BUILD_JOBS["oauth"])
        with self.assertRaises(b.Refused):
            b.identity(env, "iam")

    def test_approved_wrapper_is_attested_without_clearing_its_environment(self):
        with tempfile.TemporaryDirectory() as temporary:
            value = b.flags({"RUSTC_WRAPPER": "sccache", "CARGO_HOME": str(Path(temporary) / "home")},
                            Path(temporary), b.compiler_cache_module().expected_attestation)
            self.assertEqual(value["environment"]["RUSTC_WRAPPER"], "sccache")
            self.assertEqual(value["compiler_cache"], b.compiler_cache_module().expected_attestation())

    def test_inventory_includes_migration_and_exact_selected_packages(self):
        self.assertEqual(b.inventory(b.ROOT, "iam"), {"iam-service": "iam-service", "iam-migration": "iammigration"})
        self.assertEqual(b.inventory(b.ROOT, "oauth"), OUTPUTS)
        self.assertEqual(b.inventory(b.ROOT, "ext-authz"), {"ext-authz": "ext-authz"})
        with self.assertRaises(b.Refused):
            b.inventory(b.ROOT, "../other")

    def test_elf_platform_and_instrumentation_are_not_inferred_from_profile(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "binary"
            path.write_bytes(executable())
            self.assertEqual(b.elf(path, inspect), ELF)
            for data in (b"MZ" + b"a" * 64, executable(b"__llvm_profile_runtime"),
                         executable(b"__llvm_prf_cnts"), executable(b"__llvm_covmap")):
                path.write_bytes(data)
                with self.assertRaises(b.Refused):
                    b.elf(path, inspect)
            path.write_bytes(executable(b"a" * (1024 * 1024 - 70) + b"__llvm_profile_runtime"))
            with self.assertRaises(b.Refused):
                b.elf(path, inspect)

    def test_wrong_architecture_interpreter_or_absent_dynamic_metadata_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "binary"
            raw = bytearray(executable())
            struct.pack_into("<H", raw, 18, 183)
            path.write_bytes(raw)
            with self.assertRaises(b.Refused):
                b.elf(path, inspect)
            path.write_bytes(executable())
            with self.assertRaises(b.Refused):
                b.elf(path, lambda args: "")

    def test_flags_wrappers_and_cargo_config_cannot_hide_coverage(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            clean = {"CARGO_HOME": str(root / "cargo-home")}
            self.assertEqual(b.flags(clean, root)["environment"], {name: "" for name in b.FLAG_NAMES})
            for name in b.FLAG_NAMES:
                with self.subTest(name=name), self.assertRaises(b.Refused):
                    b.flags({**clean, name: "instrument"}, root)
            with self.assertRaises(b.Refused):
                b.flags({**clean, "CARGO_PROFILE_DEV_OPT_LEVEL": "1"}, root)
            (root / ".cargo").mkdir()
            (root / ".cargo/config.toml").write_text('[build]\nrustflags=["-Cinstrument-coverage"]\n')
            with self.assertRaises(b.Refused):
                b.flags(clean, root)

    def test_repository_clippy_aliases_do_not_change_or_instrument_builtin_builds(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / ".cargo").mkdir()
            config = root / ".cargo/config.toml"
            config.write_text((b.ROOT / ".cargo/config.toml").read_text(encoding="utf-8"), encoding="utf-8")
            accepted = b.flags({"CARGO_HOME": str(root / "cargo-home")}, root)
            self.assertEqual(accepted["cargo_config_sha256"], {"0": b.sha(config)})
            self.assertEqual(accepted["environment"], {name: "" for name in b.FLAG_NAMES})

    def test_alias_exception_cannot_admit_build_shell_target_or_environment_overrides(self):
        bad = ['[alias]\nbuild=["clippy"]\n', '[alias]\nclippy-ci-tests="!arbitrary-command"\n',
               '[alias]\nclippy-ci-production=["build"]\n', '[build]\nrustflags=["-Cinstrument-coverage"]\n',
               '[env]\nRUSTFLAGS="-Cinstrument-coverage"\n',
               '[target.x86_64-unknown-linux-gnu]\nrustflags=["-Cinstrument-coverage"]\n']
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / ".cargo").mkdir()
            config = root / ".cargo/config.toml"
            environment = {"CARGO_HOME": str(root / "cargo-home")}
            for value in bad:
                config.write_text(value, encoding="utf-8")
                with self.subTest(value=value), self.assertRaises(b.Refused):
                    b.flags(environment, root)
            config.write_text('[build]\njobs=24\n', encoding="utf-8")
            (root / "cargo-home").mkdir()
            (root / "cargo-home/config.toml").write_text('[alias]\nclippy-ci-tests=["clippy"]\n')
            with self.assertRaises(b.Refused):
                b.flags(environment, root)

    def test_each_manifest_provenance_field_is_bound_to_expected_source(self):
        for name, value in EXPECTED.items():
            changed = manifest()
            changed[name] = value + 1 if type(value) is int else value + "other"
            with self.subTest(field=name), self.assertRaises(b.Refused):
                b.validate_manifest(changed, EXPECTED, OUTPUTS)
        for field, value in (("schema", "future"), ("cargo_profile", "release"), ("instrumentation", "llvm"),
                             ("job_name", "Build (untrusted)"), ("producer_os", "ubuntu-22.04")):
            with self.assertRaises(b.Refused):
                b.validate_manifest({**manifest(), field: value}, EXPECTED, OUTPUTS)

    def test_existing_cargo_package_underscore_is_valid_but_flags_and_paths_are_not(self):
        # Real IAM matrix includes iam-http_server. The consumer never executes
        # these metadata arguments, but must recognize legal Cargo names.
        value = manifest()
        value["build_args"] += ["--package", "iam-http_server"]
        b.validate_manifest(value, EXPECTED, OUTPUTS)
        for invalid in ("../iam-http_server", "--release", "iam; command", "iam/http_server"):
            changed = copy.deepcopy(value)
            changed["build_args"][-1] = invalid
            with self.subTest(invalid=invalid), self.assertRaises(b.Refused):
                b.validate_manifest(changed, EXPECTED, OUTPUTS)

    def test_closed_archive_and_internal_hashes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "bundle.tar.gz"
            bundle(path)
            value = b.unpack(path, root / "accepted", EXPECTED, OUTPUTS, lambda path: ELF)
            self.assertEqual(value["source_sha"], SHA)
            self.assertEqual((root / "accepted/oauth-connect-service").read_bytes(), executable())
            with self.assertRaises(b.Refused):
                b.unpack(path, root / "accepted", EXPECTED, OUTPUTS, lambda path: ELF)
            bundle(path, data=executable(b"corrupted"), value=manifest())
            with self.assertRaises(b.Refused):
                b.unpack(path, root / "bad-size", EXPECTED, OUTPUTS, lambda path: ELF)
            changed = manifest()
            changed["files"][0]["sha256"] = "0" * 64
            bundle(path, value=changed)
            with self.assertRaises(b.Refused):
                b.unpack(path, root / "bad-hash", EXPECTED, OUTPUTS, lambda path: ELF)

    def test_extra_traversal_duplicate_and_links_are_not_extracted(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for index, name in enumerate(("../../escape", "/absolute", "manifest.json", "foreign")):
                extra = tarfile.TarInfo(name)
                if index == 3:
                    extra.type, extra.linkname = tarfile.SYMTYPE, "../../escape"
                path = root / "bundle.tar.gz"
                bundle(path, extra=extra)
                with self.subTest(name=name), self.assertRaises(b.Refused):
                    b.unpack(path, root / str(index), EXPECTED, OUTPUTS, lambda path: ELF)
            self.assertFalse((root / "escape").exists())

    def test_missing_file_profile_override_unknown_field_and_malformed_tar_refused(self):
        for mutation in (lambda m: m["files"].clear(), lambda m: m.update(secret="bad"),
                         lambda m: m["files"][0].update(path="../../escape"),
                         lambda m: m["flags"]["environment"].update(RUSTFLAGS="-Cinstrument-coverage")):
            value = manifest()
            mutation(value)
            with self.assertRaises(b.Refused):
                b.validate_manifest(value, EXPECTED, OUTPUTS)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "bundle.tar.gz"
            path.write_bytes(b"invalid")
            with self.assertRaises(b.Refused):
                b.unpack(path, Path(directory) / "output", EXPECTED, OUTPUTS)


def run():
    return dict(id=789, run_attempt=1, workflow_id=456, path=".github/workflows/ci.yml", event="push",
                head_branch="master", head_sha=SHA, repository={"id": 123, "full_name": "owner/repo"},
                head_repository={"id": 123, "full_name": "owner/repo"})


def artifacts():
    return [dict(id=index + 1, name=f"k6-binaries-{role}-789-1", digest="sha256:" + "d" * 64,
                 expires_at="2030-01-01T00:00:00Z", expired=False, size_in_bytes=100,
                 workflow_run={"id": 789, "head_sha": SHA}) for index, role in enumerate(b.ROLES)]


class ArtifactTrustTests(unittest.TestCase):
    def test_exact_attempt_builds_succeed_even_when_overall_ci_is_not_complete(self):
        value = {**run(), "status": "in_progress", "conclusion": None}
        a.validate_run(value, "owner/repo", 123, 456, 789, 1, SHA)
        a.validate_jobs([dict(name=name, status="completed", conclusion="success") for name in (*b.ROLES.values(), a.WEB_JOB)])
        self.assertEqual(set(a.select_artifacts(artifacts(), 789, 1, SHA)), set(b.ROLES))

    def test_foreign_pr_fork_attempt_workflow_and_sha_are_refused(self):
        variants = [dict(event="pull_request"), dict(head_branch="feature"), dict(workflow_id=999),
                    dict(run_attempt=2), dict(id=999), dict(head_sha="e" * 40), dict(path=".github/workflows/other.yml"),
                    dict(head_repository={"id": 999, "full_name": "foreign/fork"})]
        for changed in variants:
            with self.subTest(changed=changed), self.assertRaises(b.Refused):
                a.validate_run({**run(), **changed}, "owner/repo", 123, 456, 789, 1, SHA)

    def test_internal_pr_ci_source_admits_same_repo_master_pr_and_refuses_forks(self):
        head_sha = "e" * 40
        env = dict(
            GITHUB_EVENT_NAME="pull_request", GITHUB_BASE_REF="master",
            GITHUB_REF="refs/pull/42/merge", GITHUB_REPOSITORY="owner/repo",
            GITHUB_WORKFLOW_REF="owner/repo/.github/workflows/ci.yml@refs/pull/42/merge",
            GITHUB_JOB="e2e", GITHUB_RUN_ID="789", GITHUB_RUN_ATTEMPT="1",
            GITHUB_SHA=SHA, K6_PR_MODE="false",
        )
        self.assertTrue(a.internal_pr_ci_source(env, "789", "1", SHA))
        self.assertTrue(a.current_ci_source(env, "789", "1", SHA))
        for bad in (
            dict(GITHUB_BASE_REF="feature"),
            dict(GITHUB_REF="refs/heads/feature"),
            dict(GITHUB_WORKFLOW_REF="owner/repo/.github/workflows/other.yml@refs/pull/42/merge"),
            dict(K6_PR_MODE="true"),
            dict(GITHUB_EVENT_NAME="pull_request_target"),
        ):
            with self.subTest(bad=bad):
                self.assertFalse(a.internal_pr_ci_source({**env, **bad}, "789", "1", SHA))
        pr_run = {**run(), "event": "pull_request", "head_branch": "fix/demo", "head_sha": head_sha}
        a.validate_run(pr_run, "owner/repo", 123, 456, 789, 1, SHA, artifact_sha=head_sha, event="pull_request")
        for bad in (
            dict(head_repository={"id": 999, "full_name": "foreign/fork"}),
            dict(head_sha="f" * 40),
            dict(event="push"),
        ):
            with self.subTest(bad=bad), self.assertRaises(b.Refused):
                a.validate_run({**pr_run, **bad}, "owner/repo", 123, 456, 789, 1, SHA,
                               artifact_sha=head_sha, event="pull_request")

    def test_missing_failed_duplicate_and_running_build_jobs_are_refused(self):
        jobs = [dict(name=name, status="completed", conclusion="success") for name in (*b.ROLES.values(), a.WEB_JOB)]
        for invalid in (jobs[:-1], jobs + [jobs[0]], [{**jobs[0], "conclusion": "failure"}, *jobs[1:]],
                        [{**jobs[0], "status": "in_progress"}, *jobs[1:]]):
            with self.assertRaises(b.Refused):
                a.validate_jobs(invalid)

    def test_resolve_producer_attempts_accepts_retained_builds_on_failed_rerun_and_refuses_regressions(self):
        names = [*b.ROLES.values(), a.WEB_JOB]
        attempt1 = [
            dict(name=name, run_id=789, run_attempt=1, head_sha=SHA, status="completed", conclusion="success",
                 created_at="2026-12-24T13:56:18Z", started_at="2026-12-24T13:56:20Z",
                 completed_at="2026-12-24T13:59:00Z", runner_id=100 + idx)
            for idx, name in enumerate(names)
        ]
        # GitHub materializes retained copies with completed_at < created_at in attempt 2.
        retained2 = [
            {**job, "run_attempt": 2, "created_at": "2026-12-24T14:31:55Z"}
            for job in attempt1
        ]
        resolved = a.resolve_producer_attempts(attempt1 + retained2, run_id=789, current_attempt=2, head_sha=SHA)
        self.assertEqual(resolved, {role: 1 for role in (*b.ROLES, "web")})

        # Even if GitHub has not materialized all retained copies yet, attempt 1 actual successes resolve to 1.
        resolved_pending_copy = a.resolve_producer_attempts(
            attempt1 + retained2[:2], run_id=789, current_attempt=2, head_sha=SHA,
        )
        self.assertEqual(resolved_pending_copy, {role: 1 for role in (*b.ROLES, "web")})

        # Mixed attempts: IAM re-ran in attempt 2 while others were retained from attempt 1.
        iam_rerun = dict(
            name=b.ROLES["iam"], run_id=789, run_attempt=2, head_sha=SHA, status="completed", conclusion="success",
            created_at="2026-12-24T14:31:51Z", started_at="2026-12-24T14:31:54Z",
            completed_at="2026-12-24T14:35:00Z", runner_id=999,
        )
        mixed = a.resolve_producer_attempts(attempt1 + [iam_rerun, *retained2[1:]], run_id=789, current_attempt=2, head_sha=SHA)
        self.assertEqual(mixed["iam"], 2)
        self.assertEqual(mixed["web"], 1)
        items = artifacts()
        items.append({**items[0], "id": 99, "name": "k6-binaries-iam-789-2"})
        selected = a.select_artifacts(items, 789, 2, SHA, role_attempts=mixed)
        self.assertEqual(selected["iam"]["name"], "k6-binaries-iam-789-2")
        self.assertEqual(selected["recovery"]["name"], "k6-binaries-recovery-789-1")

        # Never fall back past a failed attempt-2 rerun or accept an orphan retained copy or wrong SHA.
        for bad in (
            attempt1 + [{**iam_rerun, "conclusion": "failure"}, *retained2[1:]],
            retained2,  # retained copy without matching original execution
            attempt1 + [{**retained2[0], "head_sha": "f" * 40}, *retained2[1:]],
            attempt1 + [{**retained2[0], "run_id": 999}, *retained2[1:]],
        ):
            with self.assertRaises(b.Refused):
                a.resolve_producer_attempts(bad, run_id=789, current_attempt=2, head_sha=SHA)

    def test_expiration_corruption_attempt_mix_and_missing_digest_are_refused(self):
        changes = [dict(expired=True), dict(expires_at="2000-01-01T00:00:00Z"), dict(digest=None),
                   dict(digest="sha256:bad"), dict(name="k6-binaries-iam-789-2"),
                   dict(workflow_run={"id": 999, "head_sha": SHA}), dict(workflow_run={"id": 789, "head_sha": "f" * 40})]
        for change in changes:
            values = artifacts()
            values[0].update(change)
            with self.subTest(change=change), self.assertRaises(b.Refused):
                a.select_artifacts(values, 789, 1, SHA)
        for values in (artifacts()[:-1], artifacts() + [artifacts()[0]]):
            with self.assertRaises(b.Refused):
                a.select_artifacts(values, 789, 1, SHA)

    def test_closed_zip_is_not_a_general_archive_extractor(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for index, name in enumerate(("bundle.tar.gz", "../bundle.tar.gz", "foreign")):
                path = root / "archive.zip"
                with zipfile.ZipFile(path, "w") as archive:
                    archive.writestr(name, b"payload")
                if index == 0:
                    a.unwrap_zip(path, root / str(index))
                    self.assertEqual((root / str(index)).read_bytes(), b"payload")
                else:
                    with self.assertRaises(b.Refused):
                        a.unwrap_zip(path, root / str(index))

    def test_download_requires_api_archive_digest_before_unwrap(self):
        class Opener:
            def open(self, request, timeout):
                return io.BytesIO(b"actual archive")
        github = a.GitHub("owner/repo", "test-token-not-exported")
        github.opener = Opener()
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(b.Refused):
                github.download({"id": 1, "digest": "sha256:" + "0" * 64}, Path(directory) / "file")

    def test_download_retries_transient_500_without_retrying_digest_mismatch(self):
        from urllib.error import HTTPError
        payload = b"verified archive"
        digest = "sha256:" + hashlib.sha256(payload).hexdigest()
        attempts = {"count": 0}
        sleeps = []

        class FlakyOpener:
            def open(self, request, timeout):
                attempts["count"] += 1
                if attempts["count"] == 1:
                    raise HTTPError("private-url", 500, "transient", {}, io.BytesIO(b""))
                return io.BytesIO(payload)

        github = a.GitHub("owner/repo", "test-token-not-exported")
        github.opener = FlakyOpener()
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "bundle.zip"
            github.download({"id": 7, "digest": digest}, out, sleep=sleeps.append)
            self.assertEqual(out.read_bytes(), payload)
            self.assertEqual(attempts["count"], 2)
            self.assertEqual(sleeps, [2.0])

    def test_api_diagnostic_is_closed_and_does_not_repeat_an_admission(self):
        from urllib.error import HTTPError, URLError
        github = a.GitHub("owner/repo", "test-token-not-exported")
        for failure, expected in (
            (HTTPError("private-url", 503, "private-reason", {}, io.BytesIO(b"private")), "API_HTTP_503"),
            (HTTPError("private-url", 403, "private-reason", {}, io.BytesIO(b"private")), "API_HTTP_403"),
            (HTTPError("private-url", 418, "private-reason", {}, io.BytesIO(b"private")), "API_HTTP_OTHER"),
            (URLError("private-reason"), "API_TRANSPORT_UNAVAILABLE"),
        ):
            with patch.object(github.opener, "open", side_effect=failure) as attempted:
                with self.assertRaises(b.Refused) as refused:
                    github.json("actions/workflows/ci.yml")
                self.assertEqual(str(refused.exception), expected)
                attempted.assert_called_once()

    def test_signed_redirect_strips_api_authorization(self):
        import urllib.request
        request = urllib.request.Request("https://api.github.com/repos/owner/repo/actions/artifacts/1/zip",
                                         headers={"Authorization": "Bearer not-for-storage", "Cookie": "private"})
        redirected = a.SafeRedirect().redirect_request(request, None, 302, "", {},
                                                       "https://store.blob.core.windows.net/archive?signature=test")
        self.assertIsNone(redirected.get_header("Authorization"))
        self.assertIsNone(redirected.get_header("Cookie"))
        with self.assertRaises(b.Refused):
            a.SafeRedirect().redirect_request(request, None, 302, "", {}, "http://127.0.0.1/archive")


class PackagingTests(unittest.TestCase):
    def test_recovery_inventory_includes_monolith_and_closed_companion_binaries(self):
        self.assertEqual(b.inventory(b.ROOT, b.RECOVERY_ROLE), {
            "oodhive-monolith": "oodhive-monolith",
            "hive-service": "hive-service", "manifesto-service": "manifesto-service",
            "telegraph-service": "telegraph-service",
            "work-connect-service": "work-connect-service",
            "sentinel-sync": "sentinel-sync",
            "hive-migration": "hivemigration",
            "manifesto-migration": "manifestomigration",
            "telegraph-migration": "telegraphmigration",
            "lazaret-migration": "migration",
        })
        self.assertEqual(b.ROLES[b.RECOVERY_ROLE], "Build (Monolith)")
        self.assertEqual(b.BUILD_JOBS[b.RECOVERY_ROLE], "build-monolith")

    def test_distinct_harness_and_target_keep_target_entrypoint_and_real_dev_profile(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source, acquired = root / "source", root / "acquired"
            (source / "ops/deploy/build").mkdir(parents=True)
            (source / "services/IAMRusty").mkdir(parents=True)
            acquired.mkdir()
            (source / "Cargo.lock").write_text("target-lock")
            (source / "services/IAMRusty/docker-entrypoint.sh").write_text("#!/bin/sh\n# target revision\n")
            import shutil
            shutil.copyfile(b.ROOT / "ops/deploy/build/targets.json", source / "ops/deploy/build/targets.json")
            selected = dict(schema="aiforall.k6-selection/v1", **{key: EXPECTED[key] for key in
                            ("repository", "repository_id", "workflow_id", "run_id", "run_attempt", "source_sha")},
                            artifacts={role: {"id": index + 1} for index, role in enumerate(b.ROLES)})
            web = acquired / "web.zip"
            with zipfile.ZipFile(web, "w") as archive:
                archive.writestr("source-revision", SHA + "\n")
                archive.writestr("aiforall-web", executable())
                archive.writestr("dist/index.html", "<html>fixture</html>")
                archive.writestr("dist/assets/index-fixture.js", "export {}")
            selected["web"] = dict(name=f"k6-binaries-web-{selected['run_id']}-{selected['run_attempt']}",
                                   digest="sha256:" + b.sha(web), size_in_bytes=web.stat().st_size)
            with self.assertRaisesRegex(b.Refused, "WEB_SOURCE_REVISION"):
                p.unpack_web(web, root / "wrong-source", {**selected, "source_sha": "1" * 40})
            (acquired / "selection.json").write_text(json.dumps(selected))
            for role in b.ROLES:
                value = manifest()
                value.update(role=role, job=b.BUILD_JOBS[role], job_name=b.ROLES[role], cargo_lock_sha256=b.sha(source / "Cargo.lock"),
                             inventory_sha256=b.sha(source / "ops/deploy/build/targets.json"))
                value["files"] = []
                outputs = b.inventory(source, role)
                value["build_args"] = ["build", "--locked"]
                with tarfile.open(acquired / (role + ".tar.gz"), "w:gz") as archive:
                    for package, name in outputs.items():
                        raw = executable()
                        value["files"].append(dict(package=package, name=name, path="bin/" + name,
                                                  size=len(raw), sha256=hashlib.sha256(raw).hexdigest(), elf=ELF))
                        value["build_args"] += ["--package", package]
                        member = tarfile.TarInfo("bin/" + name)
                        member.size = len(raw)
                        archive.addfile(member, io.BytesIO(raw))
                    raw = json.dumps(value).encode()
                    member = tarfile.TarInfo("manifest.json")
                    member.size = len(raw)
                    archive.addfile(member, io.BytesIO(raw))
            def unpack(*args):
                return b.unpack(*args, inspect=lambda path: ELF)
            with patch.object(p, "command", side_effect=[SHA, SDK, "e" * 40]), \
                    patch.object(p, "unpack", side_effect=unpack), patch.object(p, "elf", return_value=ELF):
                result = p.prepare(acquired, source, root / "context")
            self.assertEqual(result["harness_sha"], "e" * 40)
            self.assertEqual(result["target_sha"], SHA)
            self.assertEqual(result["cargo_profile"], "dev")
            self.assertEqual((root / "context/services/IAMRusty/docker-entrypoint.sh").read_text(),
                             "#!/bin/sh\n# target revision\n")
            self.assertEqual((root / "context/release/source-revision").read_text().strip(), SHA)
            self.assertEqual(len(list((root / "context/release").iterdir())), 8)
            self.assertEqual({path.name for path in (root / "context/release/recovery").iterdir()},
                             set(b.inventory(source, b.RECOVERY_ROLE).values()) | {"aiforall-web", "dist"})

    def test_runtime_and_packaging_are_compile_free(self):
        lock = p.runtime_lock()
        self.assertRegex(lock["runtime"], r"^ubuntu:24\.04@sha256:[a-f0-9]{64}$")
        dockerfile = (CI / "Dockerfile.artifacts").read_text()
        self.assertNotIn("RUN ", dockerfile)
        workflow = (b.ROOT / ".github/workflows/k6-images.yml").read_text()
        self.assertNotIn("cargo build", workflow)
        self.assertNotIn("cargo test", workflow)
        self.assertIn("workflow_dispatch:", workflow)
        self.assertNotIn("workflow_run:", workflow)
        self.assertNotIn("pull_request_target", workflow)

    def test_unresolved_runtime_dependencies_are_not_a_pass(self):
        packager = object.__new__(p.Packager)
        packager.owned_containers = set()
        packager.record = lambda *args, **kwargs: None
        packager.retire = lambda identity: packager.owned_containers.remove(identity)
        with patch.dict(os.environ, {"GITHUB_RUN_ID": "789", "GITHUB_RUN_ATTEMPT": "1"}), \
                patch.object(p, "command", side_effect=["a" * 64, "libssl.so.3 => not found"]):
            with self.assertRaises(b.Refused):
                packager.abi("local/image:run", ["/app/service"])
        self.assertFalse(packager.owned_containers)


if __name__ == "__main__":
    unittest.main()
